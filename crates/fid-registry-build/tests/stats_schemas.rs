//! Validate the actual RPT.STATS requests and canonical responses at the bus boundary.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::unit::Normalised;
use fid_bus::validate::{Compiled, Hooks, RefLookup};
use fid_canon::{parse, CValue};
use fid_registry::{tool_name, SideEffect};
use fid_stats_cmd::dataset::{Candidate, Column, Reading, Snapshot};
use fid_stats_cmd::dispatch::{StatsSession, WriteContext};

struct NoHooks;

impl Hooks for NoHooks {
    fn literal(&self, _: &str, _: &CValue) -> Result<Normalised, BusError> {
        Err(BusError::Validation(ValidationReason::UnitMismatch, Detail::new("no authored quantities")))
    }

    fn entity(&self, _: &str) -> RefLookup {
        RefLookup::Missing
    }
}

#[test]
fn statistics_declarations_match_the_wire() {
    let mut source = Snapshot::default();
    source.project.heads.insert("P".into(), [1u8; 32].into());
    source.project.columns.insert("C1".into(), Column::new("C1", "length", "mm"));
    for (run, sequence) in [("r1", 1), ("r2", 2)] {
        let row = Reading::new(run, "P", run, f64::from(sequence), "length", "mm");
        let mut candidate = Candidate::new("C1", row);
        candidate.part_sequence = Some(i64::from(sequence));
        source.project.records.push(candidate);
        source.runs.insert(run.to_owned());
    }
    let mut session = StatsSession::default();
    let defs = fid_stats_cmd::command_defs().unwrap();
    let definition = r#"{"name":"Bore","source":{"runs":"all"},"order":"part-sequence"}"#;
    let chart = r#"{"dataset":"$id","char":"C1","chart":"imr","min_subgroups":2}"#;
    let dashboard = include_str!("../../../fixtures/rpt/stats/dashboard/dashboard_basic.json");
    let control = r#"{"dataset":"$id","char":"C1","chart":"imr","rule_set":"beyond_limits@1","ignore_frozen":false}"#;
    let requests = [
        ("save_dataset", r#"{"def":$def}"#),
        ("list_dataset", "{}"),
        ("exclude_dataset", r#"{"dataset":"$id","record":"r2","reason":"Recheck"}"#),
        ("compute_summary", r#"{"dataset":"$id"}"#),
        ("reinclude_dataset", r#"{"dataset":"$id","record":"r2"}"#),
        ("compute_dataset", r#"{"dataset":$def}"#),
        ("step_dataset", r#"{"dataset":"$id","move":"first"}"#),
        ("compare_parts", r#"{"dataset":"$id","a":"r1","b":"r2"}"#),
        ("compare_reference", r#"{"dataset":"$id","piece":"r1","reference":"r2"}"#),
        ("compute_capability", r#"{"dataset":"$id","min_n":2}"#),
        ("compute_limits", chart),
        ("freeze_limits", chart),
        ("build_chart", r#"{"dataset":"$id","char":"C1","kind":"histogram","rule":"fixed_width@1:0.5:-1e0"}"#),
        ("build_control_chart", control),
        ("save_dashboard", r#"{"dashboard":$view}"#),
        ("list_dashboard", "{}"),
        ("open_dashboard", r#"{"dashboard":"$dashboard"}"#),
        ("unfreeze_limits", r#"{"char":"C1","chart":"imr"}"#),
    ];
    assert_eq!(requests.len(), defs.len());
    // Use the data-set ID referenced by the six-tile dashboard fixture.
    let dataset = "01932ce1-0a01-7000-8000-00000000000a";
    let dashboard_id = "01940000-0000-7000-8000-000000000003";
    for (verb, template) in requests {
        let id = format!("stats.{verb}");
        let def = defs.iter().find(|def| def.id == id).unwrap();
        let raw = template
            .replace("$id", dataset)
            .replace("$view", dashboard)
            .replace("$def", definition)
            .replace("$dashboard", dashboard_id);
        let params = Compiled::compile(&def.params_schema).unwrap();
        let value = parse(raw.as_bytes()).unwrap();
        params.evaluate(&value, &NoHooks).unwrap_or_else(|f| panic!("{id}: {} {}", f.pointer, f.message));
        let CValue::Obj(mut invalid) = value else { panic!("request must be an object") };
        invalid.insert("principal".into(), CValue::Str("other".into()));
        assert!(params.evaluate(&CValue::Obj(invalid), &NoHooks).is_err(), "{id} accepted a wire principal");

        let new_id = match verb {
            "save_dataset" => dataset,
            "save_dashboard" => dashboard_id,
            _ => "01940000-0000-7000-8000-000000000002",
        };
        let context = (def.side_effect == SideEffect::W2).then_some(WriteContext { principal: "operator", new_id });
        let tool = tool_name(&def.id, def.major);
        let bytes = session.invoke_mcp(&source, &tool, raw.as_bytes(), context).unwrap_or_else(|e| panic!("{id}: {e}"));
        let result = Compiled::compile(&def.result_schema).unwrap();
        result
            .evaluate_result(&parse(&bytes).unwrap(), &NoHooks)
            .unwrap_or_else(|f| panic!("{id}: {} {}", f.pointer, f.message));
    }
}

#[test]
fn chart_and_dashboard_contracts_reject_invalid_wire_values() {
    let defs = fid_stats_cmd::command_defs().unwrap();
    let def = |id: &str| defs.iter().find(|d| d.id == id).unwrap();
    let save = Compiled::compile(&def("stats.save_dashboard").params_schema).unwrap();
    let cached = include_str!("../../../fixtures/rpt/stats/dashboard/dashboard_with_values.json");
    let request = format!(r#"{{"dashboard":{cached}}}"#);
    assert!(save.evaluate(&parse(request.as_bytes()).unwrap(), &NoHooks).is_err());

    let chart = def("stats.build_chart");
    let params = Compiled::compile(&chart.params_schema).unwrap();
    let trend = br#"{"dataset":"ds","char":"C1","kind":"trend","rule":"sturges@1"}"#;
    assert!(params.evaluate(&parse(trend).unwrap(), &NoHooks).is_err());
    let result = Compiled::compile(&chart.result_schema).unwrap();
    let fixture = include_str!("../../../fixtures/rpt/stats/chart_series/v1_examples/trend.json");
    let accepts = |s: &str| result.evaluate_result(&parse(s.as_bytes()).unwrap(), &NoHooks).is_ok();
    assert!(accepts(fixture));
    for invalid in ["0x7ff0000000000000", "0xfff8000000000000", "0000000000000000"] {
        assert!(!accepts(&fixture.replacen("0x0000000000000000", invalid, 1)), "{invalid}");
    }
    let mut tombstone = parse(fixture.as_bytes()).unwrap();
    let CValue::Obj(series) = &mut tombstone else { panic!("expected series") };
    let Some(CValue::Obj(provenance)) = series.get_mut("provenance") else { panic!("expected provenance") };
    provenance.insert("dataset_digest".into(), CValue::Str(format!("sha256:{}", "0".repeat(64))));
    assert!(result.evaluate_result(&tombstone, &NoHooks).is_err());
}
