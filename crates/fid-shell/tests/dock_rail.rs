//! Acceptance tests of the workflow rail (`VIZ.SHELL.DOCK.RAIL`) on `fixtures/viz/rail-4step` and
//! the elements of `fixtures/viz/scene-doc-small`. AC-4 is also run in the application.
#![cfg(not(target_family = "wasm"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_shell::{
    evaluate_rail, AxRole, DockHost, ElementState, InspectionOptions, PanelHost as _, PanelScaleContext, RailFacts,
    RailSpec, ResultOutcome, StepState, TreeRowModel, WorkflowRail,
};
use std::sync::{Arc, Mutex};
use std::time::Instant;

fn spec() -> RailSpec {
    RailSpec::from_json_bytes(include_bytes!("../../../fixtures/viz/rail-4step/rail.json")).unwrap()
}
fn row(id: &str, kind: &str, status: ResultOutcome) -> TreeRowModel {
    TreeRowModel {
        entity_id: id.into(),
        parent: None,
        kind: kind.into(),
        name: String::new(),
        status,
        state: ElementState::Current,
        within: Vec::new(),
        visible: true,
    }
}
/// The elements of the fixture's document.
fn document() -> Vec<TreeRowModel> {
    let doc = include_str!("../../../fixtures/viz/scene-doc-small/doc.txt");
    let one = |line: &str| {
        let part: Vec<&str> = line.split(' ').collect();
        let status = part[3].strip_prefix("kernel:").and_then(|s| ResultOutcome::parse(s.split([':', '(']).next()?));
        row(part[0], part[1], status.unwrap_or(ResultOutcome::NotEvaluated))
    };
    doc.lines().map(one).collect()
}
fn alignment(status: ResultOutcome) -> TreeRowModel {
    row("00000000-0000-4000-8000-0000000000a1", "alignment", status)
}
fn states(rail: &WorkflowRail) -> Vec<(StepState, bool)> {
    rail.statuses().iter().map(|s| (s.state, s.blocked)).collect()
}

use StepState::{Done, Failed, Outdated, Todo, Unavailable};

/// A step is done only when everything in it has a result.
#[test]
fn failed_and_missing_results_do_not_look_done() {
    let state = |states: &[ElementState]| {
        let mut doc = document();
        doc.extend(states.iter().enumerate().map(|(i, s)| {
            let mut a =
                row(&format!("00000000-0000-4000-8000-0000000000b{i}"), "alignment", ResultOutcome::NotEvaluated);
            a.state = *s;
            a
        }));
        evaluate_rail(&spec(), &doc)[1].state
    };
    use ElementState::{Current, Failed as F, NotComputed, Outdated as O};
    assert_eq!(state(&[Current]), Done);
    assert_eq!(state(&[Current, NotComputed]), Todo);
    assert_eq!(state(&[NotComputed]), Todo);
    assert_eq!(state(&[Current, F, O]), Failed);
    assert_eq!(state(&[Current, O, NotComputed]), Outdated);
}

#[test]
fn ac1_to_ac3_the_steps_follow_the_project_and_nothing_else() {
    let mut rail = WorkflowRail::new(spec());
    assert_eq!(states(&rail), [(Todo, false), (Todo, true), (Todo, true), (Todo, true)]);
    let mut doc = document();
    doc.push(alignment(ResultOutcome::NotEvaluated));
    rail.update(&doc);
    // AC-1: 1 and 2 done, 3 and 4 to do.
    assert_eq!(states(&rail), [(Done, false), (Done, false), (Todo, false), (Todo, true)]);
    // AC-2: a changed import makes the alignment stale.
    doc.pop();
    doc.push(alignment(ResultOutcome::Stale));
    rail.update(&doc);
    assert_eq!(states(&rail), [(Done, false), (Outdated, false), (Todo, true), (Todo, true)]);
    // AC-3: undo takes the alignment away.
    doc.pop();
    rail.update(&doc);
    assert_eq!(states(&rail), [(Done, false), (Todo, false), (Todo, true), (Todo, true)]);
    // The same document in another order gives the same states (REQ-004).
    doc.reverse();
    assert_eq!(evaluate_rail(&spec(), &doc), rail.statuses());
}

#[test]
fn an_outdated_match_is_never_done() {
    let result = |n: u8, status| row(&format!("00000000-0000-4000-8000-0000000000b{n}"), "result", status);
    let mut doc = document();
    doc.push(result(1, ResultOutcome::Conforms));
    let third = |doc: &[TreeRowModel]| evaluate_rail(&spec(), doc)[2].state;
    assert_eq!(third(&doc), Done);
    // The query of the step asks for decided results; one that went stale still counts.
    doc.push(result(2, ResultOutcome::Stale));
    assert_eq!(third(&doc), Outdated);
}

/// REQ-005: a later success stands for the step, and what failed before is still said.
#[test]
fn a_replaced_failure_is_no_state_of_its_step() {
    let mut doc = document();
    let mut old = alignment(ResultOutcome::NotEvaluated);
    old.entity_id = "00000000-0000-8000-8000-0000000000f1".into();
    old.state = ElementState::Failed;
    doc.push(alignment(ResultOutcome::NotEvaluated));
    let replaced = std::collections::BTreeSet::from([old.entity_id.clone()]);
    let replaced = RailFacts { replaced, ..Default::default() };
    doc.insert(0, old);
    let mut rail = WorkflowRail::new(spec());
    rail.update(&doc);
    assert_eq!((rail.statuses()[1].state, rail.statuses()[1].failed_before), (Failed, false));
    rail.update_with(&doc, &replaced);
    assert_eq!((rail.statuses()[1].state, rail.statuses()[1].failed_before), (Done, true));
    // Without the success nothing is done.
    doc.pop();
    rail.update_with(&doc, &replaced);
    assert_eq!((rail.statuses()[1].state, rail.statuses()[1].failed_before), (Todo, false));
}

/// REQ-006: results that do not cover what the step before made are not all there is to do.
#[test]
fn a_step_that_is_behind_the_one_before_it_is_not_done() {
    let doc = vec![alignment(ResultOutcome::NotEvaluated)];
    let step = spec().steps[1].id.clone();
    for (behind, partly) in [(Todo, true), (Outdated, false)] {
        let more = RailFacts { behind: [(step.clone(), behind)].into(), ..Default::default() };
        let mut rail = WorkflowRail::new(spec());
        rail.update_with(&doc, &more);
        assert_eq!((rail.statuses()[1].state, rail.statuses()[1].partly), (behind, partly));
        // Without a result of its own it is simply to do.
        rail.update_with(&[], &more);
        assert_eq!((rail.statuses()[1].state, rail.statuses()[1].partly), (Todo, false));
    }
}

#[test]
fn ac4_a_step_names_its_command_and_the_rail_runs_nothing() {
    let mut rail = WorkflowRail::new(spec());
    rail.update(&document());
    assert_eq!(rail.start_of("inspect").unwrap().as_str(), "compare.surface_actual@1");
    assert_eq!(rail.start_of("nope"), None);
    let mut host = DockHost::new(1);
    host.register(WorkflowRail::panel_decl(Arc::new(Mutex::new(rail))).unwrap()).unwrap();
    let ax = host.build_ax_tree(PanelScaleContext::default(), None).unwrap();
    let tree = ax.to_inspection_tree(InspectionOptions::default());
    let step = tree.get_str("viz.rail/inspect/start").unwrap();
    assert_eq!((step.role, step.name.as_str()), (AxRole::Button, "3. Inspect"));
    assert_eq!(step.attrs.command.as_ref().unwrap().as_str(), "compare.surface_actual@1");
    assert_eq!(tree.get_str("viz.rail/import/state").unwrap().name, "[x] Done");
    assert_eq!(tree.get_str("viz.rail/inspect/state").unwrap().name, "[ ] To do");
}

#[test]
fn a_query_that_cannot_be_read_makes_its_step_unavailable() {
    let text = include_str!("../../../fixtures/viz/rail-4step/rail.json").replace("type = alignment", "kind = x");
    let rail = WorkflowRail::new(RailSpec::from_json_bytes(text.as_bytes()).unwrap());
    assert_eq!(states(&rail)[1], (Unavailable, true));
    let faults = rail.diagnostics();
    assert_eq!((faults.len(), faults[0].code.as_str()), (1, "QueryInvalid"));
    assert!(WorkflowRail::new(spec()).diagnostics().is_empty());

    let good = include_str!("../../../fixtures/viz/rail-4step/rail.json");
    for (from, to) in [
        ("fid-rail@1", "fid-rail@2"),
        ("\"align\"", "\"import\""),
        ("\"align\"", "\"../x\""),
        ("align.run_rps_vector@1", "align"),
        ("\"steps\"", "\"step\""),
    ] {
        assert!(RailSpec::from_json_bytes(good.replace(from, to).as_bytes()).is_err(), "{to}");
    }
}

#[test]
fn ten_steps_over_ten_thousand_elements() {
    let mut spec = spec();
    let step = spec.steps[1].clone();
    spec.steps = (0..10).map(|_| step.clone()).collect();
    let doc: Vec<_> = (0..10_000)
        .map(|i| row(&format!("00000000-0000-4000-8000-{i:012x}"), "feature.bore", ResultOutcome::Conforms))
        .collect();
    let start = Instant::now();
    let states = evaluate_rail(&spec, &doc);
    println!("10 steps over 10^4 elements: {:?}", start.elapsed());
    assert!(states.iter().all(|s| s.state == Todo));
}
