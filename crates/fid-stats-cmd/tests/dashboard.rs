//! Dashboard definitions, RPT.STATS.DASH.DEF AC-1 through AC-4.
#![allow(non_snake_case)] // Acceptance-test names use a double underscore.
use fid_canon::{parse, CValue};
use fid_stats::{BinRule, ChartType, EstimatorId, SubgroupMode};
use fid_stats_cmd::dashboard::{Dashboard, DashboardError, DashboardStore, TileParams, SAVE_DASHBOARD};
use fid_stats_cmd::dataset::Snapshot;
use fid_stats_cmd::dispatch::{StatsSession, WriteContext};
use fid_types::Digest;

type Test = Result<(), Box<dyn std::error::Error>>;
const DATASET: &str = "01932ce1-0a01-7000-8000-00000000000a";
const ID: &str = "01932ce1-0a02-7000-8000-00000000000b";
const SECOND: &str = "01932ce1-0a03-7000-8000-00000000000c";
const BASIC: &str = include_str!("../../../fixtures/rpt/stats/dashboard/dashboard_basic.json");
const BAD: &str = include_str!("../../../fixtures/rpt/stats/dashboard/dashboard_with_values.json");
const EXPECTED: &str = "sha256:51af8e600796ddc5b49974bc7a3b5a119f6dfb2fb6b52ef7065eadfc1ca17e26";
const WRITER: WriteContext<'static> = WriteContext { principal: "operator", new_id: ID };

fn basic() -> Result<Dashboard, Box<dyn std::error::Error>> {
    Ok(Dashboard::parse(&parse(BASIC.as_bytes())?)?)
}

fn project() -> Result<(StatsSession, Snapshot), Box<dyn std::error::Error>> {
    // A save needs references only. Deliberately leave all readings unmaterialised.
    let mut source = Snapshot::default();
    for row in include_str!("../../../fixtures/rpt/stats/three_part_run/values.csv").lines().skip(1) {
        source.runs.insert(row.split(',').nth(1).ok_or("missing run")?.into());
    }
    let mut session = StatsSession::default();
    session.invoke_cli(
        &source,
        &["save-dataset", "--name", "bore trend", "--runs", "r1,r2,r3", "--order", "part-sequence", "--json"],
        Some(WriteContext { new_id: DATASET, ..WRITER }),
    )?;
    Ok((session, source))
}

#[test]
fn ac_rpt_stats_dash_def__1() -> Test {
    let (mut session, source) = project()?;
    let file = ["save-dashboard", "--file", "approved/dashboard_basic.json", "--json"];
    let result = session.invoke_cli_with_file(&source, &file, Some(WRITER), |path: &str| {
        assert_eq!(path, "approved/dashboard_basic.json");
        Some(BASIC.as_bytes().to_vec())
    })?;
    assert_eq!(parse(&result)?, parse(format!(r#"{{"id":"{ID}","def_digest":"{EXPECTED}"}}"#).as_bytes())?);
    let list = session.invoke_cli(&source, &["list-dashboard", "--json"], None)?;
    assert_eq!(list, session.invoke_mcp(&source, "stats_list_dashboard", b"{}", None)?);
    let expected = format!(
        r#"{{"dashboards":[{{"id":"{ID}","name":"Inspection overview","dataset":"{DATASET}","tile_count":6}}]}}"#
    );
    assert_eq!(parse(&list)?, parse(expected.as_bytes())?);
    let [saved] = session.dashboards.journal() else { return Err("expected one event".into()) };
    assert!(saved.created);
    assert_eq!(saved.command(), SAVE_DASHBOARD);
    assert_eq!(saved.principal, WRITER.principal);
    assert_eq!(saved.def_digest.as_str(), EXPECTED);
    assert_eq!(session.dashboards.get(ID)?, &saved.dashboard);
    Ok(())
}

#[test]
fn ac_rpt_stats_dash_def__2() -> Test {
    let (mut session, source) = project()?;
    let payload = format!(r#"{{"dashboard":{BAD}}}"#);
    let err = session
        .invoke_mcp(&source, "stats_save_dashboard", payload.as_bytes(), Some(WRITER))
        .err()
        .ok_or("cached mean accepted")?;
    assert_eq!(err.code, "stats.dashboard_invalid");
    assert!(err.detail.contains("tiles[1]"));
    assert!(session.dashboards.journal().is_empty());
    Ok(())
}

#[test]
fn ac_rpt_stats_dash_def__3() -> Test {
    let mut session = StatsSession::default();
    assert_eq!(
        session.dashboards.save(basic()?, &session.definitions, ID, "operator"),
        Err(DashboardError::Invalid { field: "dataset".into() })
    );
    assert_eq!(session.dashboards, DashboardStore::default());
    Ok(())
}

#[test]
fn ac_rpt_stats_dash_def__4() -> Test {
    let (mut session, source) = project()?;
    let payload = format!(r#"{{"dashboard":{BASIC}}}"#);
    session.invoke_mcp(&source, "stats_save_dashboard", payload.as_bytes(), Some(WRITER))?;
    let store = &mut session.dashboards;
    let mut updated = store.get(ID)?.clone();
    updated.tiles.reverse();
    store.save(updated.clone(), &session.definitions, SECOND, "editor")?;
    let [first, second] = store.journal() else { return Err("expected two events".into()) };
    assert!(!second.created);
    assert_ne!(first.def_digest, second.def_digest);
    assert_eq!(store.get(ID)?, &updated);
    assert_eq!(store.get(SECOND), Err(DashboardError::NotFound));
    assert_eq!(DashboardStore::replay(store.journal(), &session.definitions)?, *store);
    let mut corrupted = store.journal().to_vec();
    corrupted.first_mut().ok_or("missing save")?.def_digest = Digest::TOMBSTONE;
    assert_eq!(DashboardStore::replay(&corrupted, &session.definitions), Err(DashboardError::ReplayMismatch));
    Ok(())
}

#[test]
fn rejects_unknown_fields_invalid_parameters_and_empty_filters() -> Test {
    for (target, replacement) in [
        (r#""schema": 1"#, r#""schema": 1, "results": []"#),
        (r#""schema": 1"#, r#""schema": 2"#),
        (r#""title": "Summary""#, r#""title": "Summary", "formatted": "12 mm""#),
        (r#""SUMMARY_TABLE""#, r#""AVERAGE""#),
        (r#"["C1"]"#, r#"["C1","C1"]"#),
        (r#"["C1"]"#, "[]"),
        ("part-sequence", "unknown"),
        ("sturges@1", "fixed_count@1:0"),
        ("sturges@1", "fixed_count@1:1001"),
        ("sturges@1", "fixed_width@1:NaN:0"),
        ("sturges@1", "fixed_width@1:-1:0"),
        ("imr", "xbar-r"),
        ("individuals", "fixed:26"),
        ("beyond_limits@1", "nelson@2"),
        ("mrbar_d2@1", "pooled_sd@1"),
        ("mrbar_d2@1", "typo@1"),
        ("\"min_n\": 25", "\"min_n\": 1"),
        ("\"min_n\": 25", "\"min_n\": 2.5"),
    ] {
        let raw = BASIC.replacen(target, replacement, 1);
        assert_ne!(raw, BASIC, "{target}");
        assert!(
            matches!(Dashboard::parse(&parse(raw.as_bytes())?), Err(DashboardError::Invalid { .. })),
            "{replacement}"
        );
    }
    Ok(())
}

#[test]
fn valid_modes_roundtrip_and_direct_updates_cannot_bypass_checks() -> Test {
    let (mut session, _) = project()?;
    let mut dash = basic()?;
    for params in [
        TileParams::Histogram { bins: BinRule::FixedWidth { width: 0.001, anchor: -10.125 } },
        TileParams::Histogram { bins: BinRule::FixedCount { k: 1000 } },
        TileParams::ControlChart {
            chart: ChartType::XbarS,
            subgroup: SubgroupMode::ByPiece(3),
            rules: "nelson@1".into(),
        },
        TileParams::CapabilityTable {
            subgroup: SubgroupMode::FixedSize(5),
            estimator: EstimatorId::new("sbar_c4@1")?,
            min_n: 25,
        },
    ] {
        dash.tiles.first_mut().ok_or("missing tile")?.params = params;
        assert_eq!(Dashboard::parse(&dash.to_value())?, dash);
    }
    let store = &mut session.dashboards;
    let one = dash.tiles.first().ok_or("missing tile")?.clone();
    dash.tiles = vec![one; 64];
    dash.name = "ø".repeat(200).into();
    store.save(dash, &session.definitions, ID, "operator")?;
    let before = store.clone();
    let mut bad = store.get(ID)?.clone();
    bad.tiles.push(bad.tiles.first().ok_or("missing tile")?.clone());
    assert!(store.save(bad.clone(), &session.definitions, SECOND, "operator").is_err());
    bad.tiles.truncate(1);
    bad.tiles.first_mut().ok_or("missing tile")?.title = "ø".repeat(201).into();
    assert!(store.save(bad.clone(), &session.definitions, SECOND, "operator").is_err());
    bad.tiles.clear();
    assert!(store.save(bad, &session.definitions, SECOND, "operator").is_err());
    for id in [ID, "bad", "01932ce1-0a02-4000-8000-00000000000b", "01932ce1-0a02-7000-0000-00000000000b"] {
        assert!(store.save(basic()?, &session.definitions, id, "operator").is_err());
    }
    assert_eq!(*store, before);
    Ok(())
}

#[test]
fn latest_per_id_in_name_then_id_order() -> Test {
    let (mut session, _) = project()?;
    let store = &mut session.dashboards;
    for id in [SECOND, ID] {
        store.save(basic()?, &session.definitions, id, "operator")?;
    }
    for first in [ID, SECOND] {
        let CValue::Obj(list) = store.list() else { return Err("list".into()) };
        let Some(CValue::Arr(rows)) = list.get("dashboards") else { return Err("rows".into()) };
        assert_eq!(rows.len(), 2);
        let Some(CValue::Obj(row)) = rows.first() else { return Err("row".into()) };
        assert_eq!(row.get("id"), Some(&CValue::Str(first.into())));
        if first == ID {
            let mut edit = store.get(SECOND)?.clone();
            edit.name = "A".into();
            store.save(edit, &session.definitions, "", "editor")?;
        }
    }
    Ok(())
}
