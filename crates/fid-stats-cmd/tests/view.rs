//! RPT.STATS.DASH.OPEN. A view is derived from one current data set, never cached.
#![allow(non_snake_case)] // Each AC test name ends in a double underscore and its number.
#![allow(clippy::panic)]

use fid_canon::{digest_bytes, parse, CValue};
use fid_stats_cmd::{
    dashboard::TileParams,
    dataset::{Candidate, Column, Reading, Snapshot},
    definition::OrderKey,
    dispatch::{StatsSession, WriteContext},
};
use fid_types::Digest;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;
const DATASET: &str = "01932ce1-0a01-7000-8000-00000000000a";
const DASH: &str = "01932ce1-0a02-7000-8000-00000000000b";
const LIMITS: &str = "01932ce1-0a03-7000-8000-00000000000c";
const BASIC: &str = include_str!("../../../fixtures/rpt/stats/dashboard/dashboard_basic.json");
const OPEN: &[&str] = &["open-dashboard", "--dashboard", DASH, "--json"];

fn writer(id: &str) -> WriteContext<'_> {
    WriteContext { principal: "operator", new_id: id }
}

fn sample() -> Result<(StatsSession, Snapshot)> {
    let mut source = Snapshot::default();
    source.project.heads.insert("P".into(), Digest::from_bytes([7; 32]));
    source.stages.insert("S".into());
    for line in include_str!("../../../fixtures/rpt/stats/three_part_run/values.csv").lines().skip(1) {
        let fields: Vec<_> = line.split(',').collect();
        let &[record, run, part, id, value, decision] = fields.as_slice() else { return Err("bad fixture".into()) };
        source.runs.insert(run.into());
        let col = source.project.columns.entry(id.into()).or_insert_with(|| Column::new(id, "length", "mm"));
        if id == "C1" {
            col.nominal = Some(12.);
            col.lsl = Some(7.);
            col.usl = Some(16.);
        }
        let mut c = Candidate::new(id, Reading::new(record, "P", run, value.parse()?, "length", "mm"));
        c.part_sequence = Some(part.parse()?);
        // Reverse run times to distinguish a trend's order from the definition order.
        c.run_time = c.part_sequence.map(|p| 1000 - p);
        c.stage = Some("S".into());
        c.stage_position = Some(1);
        // This scenario has one recorded nonconformance in addition to the shared
        // fixture's non-decidable reading. Do not infer it again from the limits.
        c.outcome = if id == "C3" && run == "r2" { "NONCONFORMS" } else { decision }.into();
        source.project.records.push(c);
    }
    let mut session = StatsSession::default();
    session.invoke_cli(
        &source,
        &["save-dataset", "--name", "bore trend", "--runs", "all", "--order", "part-sequence", "--json"],
        Some(writer(DATASET)),
    )?;
    session.invoke_cli(&source, &["save-dashboard", "--dashboard", BASIC, "--json"], Some(writer(DASH)))?;
    Ok((session, source))
}

fn open(session: &mut StatsSession, source: &Snapshot) -> Result<CValue> {
    Ok(parse(&session.invoke_cli(source, OPEN, None)?)?)
}

fn text(s: &str) -> CValue {
    CValue::Str(s.into())
}

#[track_caller]
fn field<'a>(v: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(o) = v else { panic!("expected object for {key}") };
    o.get(key).unwrap_or_else(|| panic!("missing {key}, available keys {:?}", o.keys()))
}

#[track_caller]
fn rows<'a>(v: &'a CValue, key: &str) -> &'a [CValue] {
    let CValue::Arr(rows) = field(v, key) else { panic!("expected array for {key}") };
    rows
}

fn body(view: &CValue, index: usize) -> &CValue {
    field(&rows(view, "tiles")[index], "body")
}

fn cells<'a>(view: &'a CValue, index: usize, id: &str) -> &'a CValue {
    let row = rows(body(view, index), "table")
        .iter()
        .find(|r| field(r, "characteristic") == &text(id))
        .unwrap_or_else(|| panic!("missing {id}"));
    field(row, "cells")
}

#[track_caller]
fn formatted(value: &CValue, formatter: &str) {
    assert_eq!(field(value, "formatter"), &text(formatter));
    assert_eq!(field(value, "formatter_version"), &CValue::Num(1.));
    for key in ["canonical", "display"] {
        assert!(matches!(field(value,key),CValue::Str(s) if !s.is_empty()));
    }
}

#[test]
fn ac_rpt_stats_dash_open__1() -> Result {
    let (mut session, s) = sample()?;
    let before =
        (session.definitions.clone(), session.dashboards.clone(), session.frozen.clone(), s.project.records.clone());
    let data = session.read(&s, DATASET)?;
    let view = open(&mut session, &s)?;
    assert_eq!(field(&view, "dashboard"), &text(DASH));
    assert_eq!(field(&view, "def_digest"), &text(session.dashboards.get(DASH)?.digest()?.as_str()));
    assert_eq!(field(&view, "dataset_digest"), &text(data.digest.as_str()));
    let tiles = rows(&view, "tiles");
    assert_eq!(tiles.len(), 6);
    for (shown, tile) in tiles.iter().zip(&session.dashboards.get(DASH)?.tiles) {
        assert_eq!(field(shown, "kind"), &text(tile.kind()));
        assert_eq!(field(shown, "title"), &text(tile.title.as_str()));
    }
    let c1 = cells(&view, 0, "C1");
    formatted(field(c1, "n"), "fmt.scalar@1");
    assert_eq!(field(field(c1, "n"), "canonical"), &text("3"));
    // C5 has one reading that no decision could be made for.
    for (id, excluded) in [("C1", "0"), ("C5", "1")] {
        assert_eq!(field(field(cells(&view, 0, id), "excluded"), "canonical"), &text(excluded), "{id}");
    }
    for (key, canonical) in
        [("min", "11.000"), ("max", "13.000"), ("mean", "12.000"), ("range", "2.000"), ("std_dev", "1.000")]
    {
        let value = field(c1, key);
        formatted(value, "fmt.length@1");
        assert_eq!(field(value, "canonical"), &text(canonical));
        assert_eq!(field(value, "unit"), &text("mm"));
    }
    for (id, key, expected) in [("C3", "NONCONFORMS", "1"), ("C3", "CONFORMS", "2"), ("C5", "NOT_DECIDABLE", "1")] {
        let value = field(cells(&view, 5, id), key);
        formatted(value, "fmt.scalar@1");
        assert_eq!(field(value, "canonical"), &text(expected));
    }
    for i in [1, 2] {
        let charts = rows(body(&view, i), "charts");
        assert_eq!(charts.len(), 1);
        assert_eq!(field(field(&charts[0], "provenance"), "dataset_digest"), field(&view, "dataset_digest"));
        let lines = rows(&tiles[i], "ref_line_text");
        assert_eq!(lines.len(), 3);
        for line in lines {
            formatted(line, "fmt.length@1");
        }
    }
    assert_eq!((session.definitions, session.dashboards, session.frozen, s.project.records), before);
    Ok(())
}

#[test]
fn ac_rpt_stats_dash_open__2() -> Result {
    let (mut session, s) = sample()?;
    let view = open(&mut session, &s)?;
    let insufficient = parse(br#"{"status":"INSUFFICIENT_DATA"}"#)?;
    for i in [3, 4] {
        assert_eq!(body(&view, i), &insufficient);
        assert!(rows(&rows(&view, "tiles")[i], "ref_line_text").is_empty());
    }
    for i in [0, 5] {
        assert_eq!(rows(body(&view, i), "table").len(), 5);
    }
    for i in [1, 2] {
        assert!(!rows(&rows(body(&view, i), "charts")[0], "points").is_empty());
        assert_eq!(rows(body(&view, i), "characteristics"), &[text("C1")]);
    }
    Ok(())
}

#[test]
fn ac_rpt_stats_dash_open__3() -> Result {
    let (mut session, mut s) = sample()?;
    let before = open(&mut session, &s)?;
    s.runs.insert("r4".into());
    s.project.heads.insert("P".into(), Digest::from_bytes([8; 32]));
    let mut fourth = Candidate::new("C1", Reading::new("rec-4-1", "P", "r4", 14., "length", "mm"));
    fourth.part_sequence = Some(4);
    fourth.run_time = Some(996);
    s.project.records.push(fourth);
    let after = open(&mut session, &s)?;
    assert_eq!(field(&before, "def_digest"), field(&after, "def_digest"));
    assert_ne!(field(&before, "dataset_digest"), field(&after, "dataset_digest"));
    assert_eq!(field(field(cells(&before, 0, "C1"), "n"), "canonical"), &text("3"));
    assert_eq!(field(field(cells(&after, 0, "C1"), "n"), "canonical"), &text("4"));
    assert_eq!(field(field(cells(&after, 0, "C1"), "mean"), "canonical"), &text("12.500"));
    assert_eq!(rows(&rows(body(&after, 1), "charts")[0], "points").len(), 4);
    Ok(())
}

#[test]
fn ac_rpt_stats_dash_open__4() -> Result {
    let (mut session, mut s) = sample()?;
    let wire = session.invoke_cli(&s, OPEN, None)?;
    let request = format!(r#"{{"dashboard":"{DASH}"}}"#);
    assert_eq!(session.invoke_mcp(&s, "stats_open_dashboard", request.as_bytes(), None)?, wire);
    s.project.records.reverse();
    assert_eq!(session.invoke_cli(&s, OPEN, None)?, wire);
    assert_eq!(
        digest_bytes(&wire).to_string(),
        // Changed on 2026-12-22: the rows of the summary table show how many results were excluded.
        "sha256:e0802c3bdce348e571a93fdf9e90ae7566c112065678698c26287cc553409f6a"
    );
    Ok(())
}

#[test]
fn ac_rpt_stats_dash_open__5() -> Result {
    let (mut session, s) = sample()?;
    for id in [LIMITS, "not-a-dashboard-id"] {
        let error = session
            .invoke_cli(&s, &["open-dashboard", "--dashboard", id, "--json"], None)
            .err()
            .ok_or("unexpected view")?;
        assert_eq!(error.code, "stats.dashboard_not_found");
    }
    for request in [r#"{"dashboard":[]}"#, r#"{"dashboard":""}"#, r#"{"dashboard":{"tiles":[]}}"#] {
        assert!(session.invoke_mcp(&s, "stats_open_dashboard", request.as_bytes(), None).is_err());
    }
    Ok(())
}

#[test]
fn alternate_trend_and_missing_characteristic_are_tile_local() -> Result {
    let (mut session, mut s) = sample()?;
    let before = open(&mut session, &s)?;
    let mut edited = session.dashboards.get(DASH)?.clone();
    edited.tiles[1].params = TileParams::Trend { order: OrderKey::RunTime };
    edited.tiles[2].chars = Some(vec!["unknown".into()]);
    session.dashboards.save(edited, &session.definitions, "", "operator")?;
    let after = open(&mut session, &s)?;
    let points = rows(&rows(body(&after, 1), "charts")[0], "points");
    assert_eq!(field(&points[0], "record"), &text("rec-3-1"));
    assert_eq!(field(&points[2], "record"), &text("rec-1-1"));
    assert_eq!(body(&after, 2), &parse(br#"{"status":"stats.char_not_in_dataset"}"#)?);
    assert_eq!(field(&before, "dataset_digest"), field(&after, "dataset_digest"));
    for i in [0, 3, 4, 5] {
        assert_eq!(body(&after, i), body(&before, i));
    }
    // A missing alternate key must not exclude that record from the base data set.
    let record = s.project.records.iter_mut().find(|r| r.record == "rec-1-1").ok_or("missing observation")?;
    record.run_time = None;
    let missing = open(&mut session, &s)?;
    assert_eq!(body(&missing, 1), &parse(br#"{"status":"stats.missing_order_key"}"#)?);
    assert_eq!(body(&missing, 0), body(&before, 0));
    assert!(rows(&rows(&missing, "tiles")[1], "ref_line_text").is_empty());
    Ok(())
}

#[test]
fn capability_cells_use_the_scalar_formatter_after_the_count_gate() -> Result {
    let (mut session, s) = sample()?;
    let mut edited = session.dashboards.get(DASH)?.clone();
    let TileParams::CapabilityTable { min_n, .. } = &mut edited.tiles[4].params else {
        return Err("missing capability".into());
    };
    *min_n = 3;
    session.dashboards.save(edited, &session.definitions, "", "operator")?;
    let view = open(&mut session, &s)?;
    let values = cells(&view, 4, "C1");
    // Values 11,12,13 have sample SD 1 and mean moving range 1. The two
    // families use 1 and 1/d2(2), respectively, with specification limits 7 and 16.
    for (key, expected) in [("pp", "1.5000"), ("ppk", "1.3333"), ("cp", "1.6920"), ("cpk", "1.5040")] {
        let cell = field(values, key);
        formatted(cell, "fmt.scalar@1");
        assert_eq!(field(cell, "canonical"), &text(expected));
    }
    let row = rows(body(&view, 4), "table").iter().find(|r| field(r, "characteristic") == &text("C1")).ok_or("C1")?;
    let basis = field(row, "basis");
    for (key, expected) in [("n", "3"), ("n_within", "3"), ("excluded", "0")] {
        assert_eq!(field(field(basis, key), "canonical"), &text(expected), "{key}");
    }
    assert_eq!(field(basis, "estimator"), &text("mrbar_d2@1"));
    let CValue::Str(constants) = field(basis, "constants") else { return Err("constants".into()) };
    assert!(constants.ends_with(" UNVERIFIED"), "{constants}");
    Ok(())
}

#[test]
fn freezing_and_unfreezing_updates_only_the_control_tile() -> Result {
    let (mut session, s) = sample()?;
    let before = open(&mut session, &s)?;
    session.invoke_cli(
        &s,
        &["freeze-limits", "--dataset", DATASET, "--char", "C1", "--chart", "imr", "--min-subgroups", "2", "--json"],
        Some(writer(LIMITS)),
    )?;
    let frozen = open(&mut session, &s)?;
    let charts = rows(body(&frozen, 3), "charts");
    assert_eq!(charts.len(), 2);
    for chart in charts {
        assert_eq!(field(field(chart, "provenance"), "frozen_limits"), &text(LIMITS));
    }
    for i in [0, 1, 2, 4, 5] {
        assert_eq!(body(&frozen, i), body(&before, i));
    }
    session.invoke_cli(&s, &["unfreeze-limits", "--char", "C1", "--chart", "imr", "--json"], Some(writer("")))?;
    assert_eq!(open(&mut session, &s)?, before);
    Ok(())
}

/// One characteristic without a number must not take the numbers of the others with it.
#[test]
fn a_short_or_untoleranced_characteristic_keeps_its_status_to_itself() -> Result {
    let (mut session, mut s) = sample()?;
    let mut edited = session.dashboards.get(DASH)?.clone();
    let TileParams::CapabilityTable { min_n, .. } = &mut edited.tiles[4].params else {
        return Err("missing capability".into());
    };
    *min_n = 3;
    edited.tiles[4].chars = Some(["C1", "C2", "C3", "C6"].map(String::from).into());
    edited.tiles[1].chars = Some(["C1", "C6", "C7"].map(String::from).into());
    session.dashboards.save(edited, &session.definitions, "", "operator")?;
    // C2 has one limit, C3 none, C6 one reading and C7 none at all.
    s.project.columns.get_mut("C2").ok_or("C2")?.usl = Some(1000.);
    for id in ["C6", "C7"] {
        let mut column = Column::new(id, "length", "mm");
        column.lsl = Some(1.);
        column.usl = Some(5.);
        s.project.columns.insert(id.into(), column);
    }
    let mut lone = Candidate::new("C6", Reading::new("rec-1-6", "P", "r1", 4., "length", "mm"));
    lone.part_sequence = Some(1);
    s.project.records.push(lone);
    let view = open(&mut session, &s)?;

    let status = |cell: &CValue| field(cell, "status").clone();
    assert_eq!(field(field(cells(&view, 4, "C1"), "ppk"), "canonical"), &text("1.3333"));
    let one_sided = cells(&view, 4, "C2");
    for (key, number) in [("cp", false), ("pp", false), ("cpk", true), ("ppk", true)] {
        if number {
            formatted(field(one_sided, key), "fmt.scalar@1");
        } else {
            assert_eq!(status(field(one_sided, key)), text("NOT_APPLICABLE"), "{key}");
        }
    }
    for key in ["cp", "cpk", "pp", "ppk"] {
        assert_eq!(status(field(cells(&view, 4, "C3"), key)), text("NO_TOLERANCE"), "{key}");
        assert_eq!(status(field(cells(&view, 4, "C6"), key)), text("INSUFFICIENT_DATA"), "{key}");
    }
    formatted(field(cells(&view, 0, "C6"), "mean"), "fmt.length@1");
    assert_eq!(status(field(cells(&view, 0, "C6"), "std_dev")), text("INSUFFICIENT_DATA"));
    assert_eq!(field(field(cells(&view, 0, "C1"), "std_dev"), "canonical"), &text("1.000"));

    assert_eq!(rows(body(&view, 1), "characteristics"), [text("C1"), text("C6")]);
    let [missing] = rows(body(&view, 1), "not_shown") else { return Err("expected one missing chart".into()) };
    assert_eq!(field(missing, "characteristic"), &text("C7"));
    assert_eq!(status(missing), text("INSUFFICIENT_DATA"));
    Ok(())
}
