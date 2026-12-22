//! Acceptance tests of the Why? panel (`VIZ.SHELL.TREE.WHY`, AC-1..AC-4).
#![cfg(not(target_family = "wasm"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_kunc::EvidenceClass;
use fid_shell::{
    Args, AxRole, DockHost, Explanation, ExplanationLine, ExplanationSection, ExplanationSource, FixActivation,
    FixService, InspectionNode, InspectionOptions, InspectionTree, MessageId, PaletteCommandDef, PaletteIndex,
    PaletteScope, PanelHost as _, PanelScaleContext, ResultOutcome, ResultRecordRef, ResultRow, ResultsPanel,
    StandardsRef, WhyPanel, REPLAY_RESULT_CMD, WHY_PANEL_ID,
};
use fid_types::{CommandId, Digest, SideEffect};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

fn fixture() -> Vec<ResultRow> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/viz/results-500/results-500.json");
    ResultsPanel::load_fixture_file(&path).unwrap()
}

/// The fixture as plain JSON, so that expected values do not come from the panel's reader.
struct Raw(CValue);

impl Raw {
    fn at(&self, key: &str) -> Raw {
        let CValue::Obj(map) = &self.0 else { panic!("no object around {key}") };
        Raw(map.get(key).unwrap_or_else(|| panic!("no field {key}")).clone())
    }

    fn list(&self) -> Vec<Raw> {
        let CValue::Arr(items) = &self.0 else { panic!("not a list") };
        items.iter().cloned().map(Raw).collect()
    }

    fn text(&self) -> String {
        let CValue::Str(text) = &self.0 else { panic!("not text") };
        text.clone()
    }
}

fn raw(id: &str) -> Raw {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/viz/results-500/results-500.json");
    let doc = Raw(fid_canon::parse(&std::fs::read(path).unwrap()).unwrap());
    doc.at("records").list().into_iter().find(|r| r.at("characteristic_id").text() == id).unwrap()
}

/// A palette holding only the replay command, with the parameters its spec leaf gives it.
fn replay_def(schema: CValue) -> PaletteCommandDef {
    PaletteCommandDef {
        command: CommandId::parse(REPLAY_RESULT_CMD).unwrap(),
        namespace: "journal".to_string(),
        title_id: MessageId::parse("why.action.replay").unwrap(),
        fallback_title: "Replay exactly".to_string(),
        description: "Recompute the recorded steps".to_string(),
        class: SideEffect::R1,
        human_only: false,
        undo: "none".to_string(),
        exposure: vec!["gui".to_string()],
        lifecycle_state: "active".to_string(),
        replaced_by: None,
        preconditions: Vec::new(),
        params_schema: schema,
        required_params: vec!["branch".to_string()],
        requires_form: true,
        synonyms: Vec::new(),
        aliases: Vec::new(),
        definition_digest: Digest::from_bytes([0x33; 32]),
    }
}

fn palette(defs: Vec<PaletteCommandDef>) -> PaletteIndex {
    PaletteIndex::from_commands(Digest::from_bytes([0xaa; 32]), defs, &PaletteScope::for_namespaces(["journal"]))
        .unwrap()
}

fn results() -> ResultsPanel {
    let mut panel = ResultsPanel::with_shipped_fixes();
    panel.set_rows(fixture()).unwrap();
    panel
}

fn why() -> WhyPanel {
    WhyPanel::new(Arc::new(FixService::shipped().unwrap()))
}

fn inspect(panel: WhyPanel) -> InspectionTree {
    let mut host = DockHost::new(1);
    host.register(WhyPanel::panel_decl(Arc::new(Mutex::new(panel))).unwrap()).unwrap();
    let ax = host.build_ax_tree(PanelScaleContext::default(), None).unwrap();
    ax.to_inspection_tree(InspectionOptions::default())
}

fn node<'a>(tree: &'a InspectionTree, key: &str) -> &'a InspectionNode {
    tree.get_str(&format!("{WHY_PANEL_ID}/{key}")).unwrap_or_else(|| panic!("no node {key}"))
}

fn say(tree: &InspectionTree, key: &str) -> String {
    node(tree, key).name.clone()
}

/// Two sentences from the catalog, one of them cited, with a hostile argument.
struct Cited;

impl ExplanationSource for Cited {
    fn explain(&self, _: &ResultRecordRef) -> Option<Explanation> {
        let id = |s: &str| MessageId::parse(s).unwrap();
        Some(Explanation {
            sections: vec![ExplanationSection {
                title: id("why.section.decision"),
                lines: vec![
                    ExplanationLine {
                        message: id("why.decision.rule"),
                        args: Args::new().with_text("rule", "guard\u{202e}band\u{0007}"),
                        standards_ref: Some(StandardsRef::new("ISO 14253-1", "2017", "5.2").unwrap()),
                    },
                    ExplanationLine {
                        message: id("why.uncertainty.level"),
                        args: Args::new().with_text("level", "UEC-2"),
                        standards_ref: None,
                    },
                ],
            }],
        })
    }
}

#[test]
fn ac1_every_field_of_the_record_is_shown_as_recorded() {
    let mut results = results();
    let request = results.activate_why_by_id("char.001").unwrap();
    let mut panel = why();
    assert!(panel.open_request(&request, &results));
    let started = Instant::now();
    let tree = inspect(panel);
    assert!(started.elapsed().as_millis() < 50, "the panel must open in under 50 ms");

    let record = raw("char.001");
    let origin = record.at("provenance");
    assert_eq!(record.at("outcome").text(), "CONFORMS");
    assert_eq!(origin.at("spec_context").at("dialect").text(), "ASME");
    assert_eq!(
        say(&tree, "provenance/algorithm"),
        format!("Algorithm: {}, version {}", origin.at("algorithm_id").text(), origin.at("algorithm_version").text())
    );
    assert_eq!(say(&tree, "provenance/kernel"), format!("Kernel version: {}", origin.at("kernel_version").text()));
    let inputs = origin.at("input_digests").list();
    assert_eq!(inputs.len(), 2);
    for (index, digest) in inputs.iter().enumerate() {
        assert_eq!(say(&tree, &format!("provenance/input_{index}")), format!("Input: {}", digest.text()));
    }
    assert_eq!(say(&tree, "provenance/journal"), format!("Journal entry: {}", origin.at("journal_entry_hash").text()));
    assert_eq!(say(&tree, "provenance/basis"), format!("Evaluation basis: {}", record.at("evaluation_basis").text()));
    assert_eq!(say(&tree, "uncertainty/level"), format!("Evidence level: {}", record.at("uec").text()));
    assert_eq!(
        say(&tree, "uncertainty/statement"),
        format!(
            "Expanded uncertainty U: {} {}",
            record.at("expanded_u").at("formatted").text(),
            record.at("unit").text()
        )
    );
    assert_eq!(say(&tree, "decision/rule"), format!("Decision rule: {}", origin.at("decision_rule_id").text()));
    assert!(say(&tree, "decision/outcome").contains("CONFORMS"));
    let context = origin.at("spec_context");
    let cited = node(&tree, "decision/spec_context").attrs.standards_ref.clone().unwrap();
    assert_eq!(cited.designator(), context.at("standard").text());
    assert_eq!(cited.edition(), context.at("edition").text());
    assert_eq!(cited.clause(), context.at("clause").text());
    assert!(say(&tree, "decision/spec_context").contains("ASME"));
    assert_eq!(say(&tree, "explanation/none"), "No explanation available");
}

#[test]
fn ac1_the_panel_opens_from_value_and_not_decidable_nodes_only() {
    let shared = Arc::new(Mutex::new(results()));
    let mut host = DockHost::new(1);
    host.register(ResultsPanel::panel_decl(Arc::clone(&shared)).unwrap()).unwrap();
    let ax = host.build_ax_tree(PanelScaleContext::default(), None).unwrap();
    let tree = ax.to_inspection_tree(InspectionOptions::default());
    let results = shared.lock().unwrap();
    let mut opened = 0;
    for n in &tree.nodes {
        let mut panel = why();
        let expected = matches!(n.role, AxRole::ValueOfRecord | AxRole::NotDecidable);
        assert_eq!(panel.open_node(n, &results), expected, "{}", n.id.as_str());
        if expected {
            opened += 1;
            let record = panel.record().unwrap();
            assert_eq!(n.attrs.entity_id.as_deref(), Some(record.entity_id().as_str()));
            assert!(n.id.as_str().contains(record.stable_key()), "{}", n.id.as_str());
        }
    }
    assert!(opened > 5);
}

#[test]
fn ac2_citations_are_structured_and_every_sentence_is_a_catalog_message() {
    let results = results();
    let mut panel = why();
    panel.add_source(Arc::new(Cited));
    panel.open(results.row_by_id("char.001").unwrap().clone());
    let tree = inspect(panel);
    let cited = node(&tree, "explanation/s0/l0");
    assert_eq!(cited.role, AxRole::Explanation);
    let reference = cited.attrs.standards_ref.clone().unwrap();
    assert_eq!((reference.designator(), reference.edition(), reference.clause()), ("ISO 14253-1", "2017", "5.2"));
    assert_eq!(cited.attrs.message_id.as_ref().unwrap().as_str(), "why.decision.rule");
    assert!(!cited.name.contains('\u{202e}') && !cited.name.contains('\u{0007}'), "{:?}", cited.name);
    assert!(say(&tree, "explanation/s0/l0_ref").contains("ISO 14253-1"));
    assert!(tree.get_str(&format!("{WHY_PANEL_ID}/explanation/none")).is_none());

    let mut words = 0;
    for n in &tree.nodes {
        let inside = n.id.as_str().starts_with(&format!("{WHY_PANEL_ID}/"));
        if inside && matches!(n.role, AxRole::Text | AxRole::Heading | AxRole::Explanation) {
            words += 1;
            assert!(n.attrs.message_id.is_some(), "WHY-UNCATALOGUED-TEXT at {}", n.id.as_str());
        }
        if n.role == AxRole::Explanation {
            assert!(n.attrs.standards_ref.is_some(), "WHY-UNCITED at {}", n.id.as_str());
        }
    }
    assert!(words > 12);
}

#[test]
fn ac3_a_uec0_record_reads_not_evaluated_and_shows_no_number() {
    let rows = fixture();
    let zero: Vec<_> = rows.iter().filter(|r| r.uec() == EvidenceClass::Uec0).collect();
    assert!(!zero.is_empty());
    for row in zero {
        let mut panel = why();
        panel.open(row.clone());
        let tree = inspect(panel);
        assert_eq!(say(&tree, "uncertainty/statement"), "not evaluated");
        assert!(tree.nodes.iter().all(|n| !n.name.contains("Expanded uncertainty")), "{}", row.stable_key());
    }
}

#[test]
fn ac4_replay_names_its_command_and_opens_its_form() {
    let results = results();
    let mut panel = why();
    assert_eq!(panel.activate_replay(None), None, "nothing to replay before a record is on show");
    panel.open(results.row_by_id("char.001").unwrap().clone());

    let schema: CValue = fid_canon::parse(
        br#"{"properties":{"branch":{"type":"string"},"from_seq":{"type":"integer"}},"required":["branch"],"type":"object"}"#,
    )
    .unwrap();
    let command = CommandId::parse(REPLAY_RESULT_CMD).unwrap();
    let index = palette(vec![replay_def(schema.clone())]);
    match panel.activate_replay(Some(&index)).unwrap() {
        FixActivation::OpenForm { command: got, missing_required, params_schema, .. } => {
            assert_eq!(got, command);
            assert_eq!(missing_required, ["branch"]);
            assert_eq!(params_schema, Some(schema));
        }
        other => panic!("replay must open its form, got {other:?}"),
    }
    panel.set_branch(Some("main".to_string()));
    match panel.activate_replay(Some(&index)).unwrap() {
        FixActivation::OpenForm { prefilled_args, missing_required, .. } => {
            assert_eq!(prefilled_args.get("branch"), Some(&CValue::Str("main".to_string())));
            assert!(missing_required.is_empty());
        }
        other => panic!("replay must open its form, got {other:?}"),
    }
    let empty = palette(Vec::new());
    assert!(matches!(panel.activate_replay(Some(&empty)), Some(FixActivation::CommandNotInScope { .. })));

    let tree = inspect(panel);
    let action = node(&tree, "actions/replay");
    assert_eq!(action.attrs.command.as_ref().unwrap().as_str(), REPLAY_RESULT_CMD);
}

#[test]
fn req4_fix_actions_come_from_the_catalogue() {
    let service = FixService::shipped().unwrap();
    let mut seen = 0;
    for row in fixture().into_iter().filter(|r| r.effective_outcome() == ResultOutcome::NotDecidable) {
        let reason = row.effective_reason_code().unwrap().as_str().to_string();
        let mut panel = why();
        panel.open(row);
        let tree = inspect(panel);
        assert_eq!(say(&tree, "decision/reason"), format!("Reason code: {reason}"));
        let expected = service.fixes(&reason);
        for (i, fix) in expected.iter().enumerate() {
            seen += 1;
            let shown = node(&tree, &format!("actions/fix_{i}"));
            assert_eq!(shown.attrs.command.as_ref().unwrap(), &fix.command);
        }
        assert_eq!(tree.get_str(&format!("{WHY_PANEL_ID}/actions/no_fix")).is_some(), expected.is_empty());
    }
    assert!(seen > 0);
}

#[test]
fn an_empty_panel_says_so() {
    let tree = inspect(why());
    assert!(say(&tree, "empty").contains("Why?"));
    assert!(tree.get_str(&format!("{WHY_PANEL_ID}/actions/replay")).is_none());
}
