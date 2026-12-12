//! Integration tests for Pillar P4 real-shell KLM workflow wiring (`p4.workflow.max_klm_actions`)
//! covering live D0 determinism, exact decimal preservation, CWD independence, monotonic ratchet
//! regression blocking, and all falsifiable `NS-ANTI-GAME` negative controls.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use fid_canon::CValue;
use fid_northstar::p4_ergonomics::{
    audit_executed_journeys, run_p4_ergonomics, ShellWorkflowHarness, SliceStage, WorkflowPreconditionEvaluator,
    WorkflowSurface, PALETTE_CATALOG_EN_REL, PALETTE_MANIFEST_DIGEST_REL, PALETTE_MANIFEST_REL,
};
use fid_northstar::targets::{
    evaluate_scoreboard, load_baseline_strict, load_targets, ratchet_baseline, MetricStatus, RawMetric,
};
use fid_shell::{CommandForm, ContextActionStrip, FormSubmitOutcome, KeyChord, KeyScope, Platform};
use fid_slice::demo_job;
use fid_surface::{ErrorCode, Outcome};
use fid_types::{CommandId, PrincipalKind};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn create(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("fid-northstar-p4-wf-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn live_p4_ergonomics_executes_real_shell_and_slice_with_d0_determinism() {
    let root = repo_root();
    let run0 = run_p4_ergonomics(&root).expect("P4 ergonomics run 0 must succeed");
    let run1 = run_p4_ergonomics(&root).expect("P4 ergonomics run 1 must succeed");

    assert_eq!(run0.len(), 2);
    assert_eq!(run0[0].id, "p4.a11y.completeness_pct");
    assert!((run0[0].value - 100.0).abs() < 1e-9);
    assert_eq!(run0[0].digest, run1[0].digest);

    assert_eq!(run0[1].id, "p4.workflow.max_klm_actions");
    assert!((run0[1].value - 8.0).abs() < 1e-9, "expected 8-action moonshot, got {}", run0[1].value);
    assert_eq!(run0[1].unit, "actions");
    assert_eq!(run0[1].digest.len(), 71);
    assert!(run0[1].digest.starts_with("sha256:"));
    assert_eq!(run0[1].digest, run1[1].digest, "wf_digest must be D0 bit-identical across runs");

    // Verify underlying harness invariants directly.
    let harness = ShellWorkflowHarness::from_repo(&root).expect("harness must boot");
    assert_eq!(harness.projection().commands.len(), 200);
    assert_eq!(harness.palette_index().len(), 161);
    assert_eq!(harness.gui_actions().len(), 31);
    assert_eq!(harness.menu_bar_total_items(), 189);

    let journeys = harness.execute_reference_journeys().expect("journeys must execute");
    assert_eq!(journeys.len(), 2);
    assert_eq!(journeys[0].id, "JOB.ACC.01");
    assert_eq!(journeys[1].id, "JOB.ACC.02");
    assert_eq!(journeys[0].steps.len(), 8);
    assert_eq!(journeys[1].steps.len(), 8);
    assert_ne!(journeys[0].package_digest, journeys[1].package_digest);
    assert_eq!(journeys[0].h2_confirmations_consumed, 1);
    assert_eq!(journeys[1].h2_confirmations_consumed, 2);
    assert_eq!(harness.ui_text_missing_message_count(), 0);

    // Exact decimal preservation ("0.0500" mm on align.run_bestfit@1 and "20.0000" mm on feature.measure_bore@1).
    let tol_val = journeys[0]
        .captured_params
        .iter()
        .find(|(cmd, _)| cmd == "align.run_bestfit@1")
        .and_then(|(_, p)| match p {
            CValue::Obj(m) => m.get("tolerance"),
            _ => None,
        })
        .and_then(|q| match q {
            CValue::Obj(m) => Some((m.get("unit"), m.get("value"))),
            _ => None,
        });
    assert_eq!(tol_val, Some((Some(&CValue::Str("mm".to_owned())), Some(&CValue::Str("0.0500".to_owned())))));

    let dia_val = journeys[1]
        .captured_params
        .iter()
        .find(|(cmd, _)| cmd == "feature.measure_bore@1")
        .and_then(|(_, p)| match p {
            CValue::Obj(m) => m.get("nominal_diameter"),
            _ => None,
        })
        .and_then(|q| match q {
            CValue::Obj(m) => Some((m.get("unit"), m.get("value"))),
            _ => None,
        });
    assert_eq!(dia_val, Some((Some(&CValue::Str("mm".to_owned())), Some(&CValue::Str("20.0000".to_owned())))));

    // Print deterministic wf_digest marker for cross-compiler MSRV 1.89 vs 1.100 bit-identity audits.
    let (audited_max, audited_digest) =
        audit_executed_journeys(&journeys, harness.palette_index(), harness.gui_actions(), harness.keymap_digest())
            .expect("independent audit_executed_journeys must pass");
    assert_eq!(audited_max, 8);
    assert_eq!(audited_digest, run0[1].digest);
    println!("P4_WORKFLOW_WF_DIGEST={audited_digest}");
}

#[test]
fn neg1_empty_steps_duplicate_or_missing_required_journey_rejected() {
    let harness = ShellWorkflowHarness::from_repo(&repo_root()).unwrap();

    // 1. Empty journey slice.
    assert_eq!(harness.audit_journeys(&[]).unwrap_err().code, "NS-ANTI-GAME");

    // 2. Empty steps on a journey.
    let mut empty_steps = harness.execute_reference_journeys().unwrap();
    empty_steps[0].steps.clear();
    empty_steps[0].bus_submitted_commands.clear();
    assert_eq!(harness.audit_journeys(&empty_steps).unwrap_err().code, "NS-ANTI-GAME");

    // 3. Duplicate journey ID.
    let mut dup = harness.execute_reference_journeys().unwrap();
    dup[1].id = "JOB.ACC.01".to_owned();
    assert_eq!(harness.audit_journeys(&dup).unwrap_err().code, "NS-ANTI-GAME");

    // 4. Missing required JOB.ACC.02.
    let mut missing = harness.execute_reference_journeys().unwrap();
    missing.pop();
    assert_eq!(harness.audit_journeys(&missing).unwrap_err().code, "NS-ANTI-GAME");
}

#[test]
fn neg2_dead_ends_or_unreached_release_rejected() {
    let harness = ShellWorkflowHarness::from_repo(&repo_root()).unwrap();

    let mut dead_end = harness.execute_reference_journeys().unwrap();
    dead_end[0].dead_ends = 1;
    assert_eq!(harness.audit_journeys(&dead_end).unwrap_err().code, "NS-ANTI-GAME");

    let mut no_release = harness.execute_reference_journeys().unwrap();
    no_release[1].reaches_verified_release = false;
    assert_eq!(harness.audit_journeys(&no_release).unwrap_err().code, "NS-ANTI-GAME");
}

#[test]
fn neg3_missing_standalone_human_only_h2_gate_rejected() {
    let harness = ShellWorkflowHarness::from_repo(&repo_root()).unwrap();

    // 1. Removing project.release_fai@1 H2 step.
    let mut no_h2 = harness.execute_reference_journeys().unwrap();
    no_h2[0].steps.pop();
    no_h2[0].bus_submitted_commands.pop();
    no_h2[0].human_confirmed_commands.clear();
    no_h2[0].h2_confirmations_consumed = 0;
    assert_eq!(harness.audit_journeys(&no_h2).unwrap_err().code, "NS-ANTI-GAME");

    // 2. Merging SliceStage::RunSlice onto the H2 step.
    let mut merged = harness.execute_reference_journeys().unwrap();
    merged[0].steps[7].slice_stage = SliceStage::RunSlice;
    assert_eq!(harness.audit_journeys(&merged).unwrap_err().code, "NS-ANTI-GAME");

    // 3. Reordering H2 release before RunSlice.
    let mut early = harness.execute_reference_journeys().unwrap();
    early[0].steps.swap(5, 7);
    for (i, s) in early[0].steps.iter_mut().enumerate() {
        s.step_index = i + 1;
    }
    early[0].bus_submitted_commands.swap(5, 7);
    assert_eq!(harness.audit_journeys(&early).unwrap_err().code, "NS-ANTI-GAME");

    // 4. Forging expects_human_only_h2 = true on a non-human_only command.
    let mut forged = harness.execute_reference_journeys().unwrap();
    forged[0].steps[0].expects_human_only_h2 = true;
    assert_eq!(harness.audit_journeys(&forged).unwrap_err().code, "NS-ANTI-GAME");
}

#[test]
fn neg4_agent_principal_or_unconfirmed_human_on_h2_rejected() {
    let harness = ShellWorkflowHarness::from_repo(&repo_root()).unwrap();

    // 1. Auditor rejects h2_confirmations_consumed < H2 step count.
    let mut unconfirmed = harness.execute_reference_journeys().unwrap();
    unconfirmed[1].h2_confirmations_consumed = 1; // JOB.ACC.02 has 2 H2 steps!
    assert_eq!(harness.audit_journeys(&unconfirmed).unwrap_err().code, "NS-ANTI-GAME");

    // 2. Auditor rejects mismatched human_confirmed_commands.
    let mut wrong_list = harness.execute_reference_journeys().unwrap();
    wrong_list[0].human_confirmed_commands = vec!["project.sign_record@1".to_owned()];
    assert_eq!(harness.audit_journeys(&wrong_list).unwrap_err().code, "NS-ANTI-GAME");

    // 3. Live WorkflowBusPort refuses H2 command when confirm_human is denied or skipped,
    //    and enforces strict one-shot confirmation consumption.
    let (mut denied_bus, _) = harness.new_workflow_bus(demo_job(), false, true).unwrap();
    assert_eq!(denied_bus.principal_kind(), PrincipalKind::Script);
    assert!(denied_bus.confirm_human().is_err(), "denied session policy must reject confirm_human()");
    let release = CommandId::parse("project.release_fai@1").unwrap();
    let mut rel_params = BTreeMap::new();
    rel_params.insert("package_name".to_owned(), CValue::Str("TEST-FAI".to_owned()));
    let env = denied_bus.submit(release, CValue::Obj(rel_params));
    assert_eq!(env.outcome, Outcome::Failed);
    assert_eq!(env.error.as_ref().map(|e| &e.code), Some(&ErrorCode::PolicyRefused));
}

#[test]
fn neg5_unregistered_hidden_or_non_gui_command_rejected() {
    let harness = ShellWorkflowHarness::from_repo(&repo_root()).unwrap();

    for bad_cmd in ["fake.invented_cmd@1", "align.hidden_debug@1", "align.cli_dump@1"] {
        let mut journeys = harness.execute_reference_journeys().unwrap();
        journeys[0].steps[2].target_id = bad_cmd.to_owned();
        journeys[0].steps[2].dispatched_command = Some(bad_cmd.to_owned());
        journeys[0].bus_submitted_commands[2] = bad_cmd.to_owned();
        assert_eq!(harness.audit_journeys(&journeys).unwrap_err().code, "NS-ANTI-GAME", "bad cmd {bad_cmd}");
    }

    // Missing dispatched_command on a step violates 1:1 bus bijection.
    let mut no_dispatch = harness.execute_reference_journeys().unwrap();
    no_dispatch[0].steps[1].dispatched_command = None;
    assert_eq!(harness.audit_journeys(&no_dispatch).unwrap_err().code, "NS-ANTI-GAME");

    // Wrong key chord or invalid ContextActionStrip slot rejected.
    let mut bad_chord = harness.execute_reference_journeys().unwrap();
    bad_chord[0].steps[4].surface =
        WorkflowSurface::KeymapChord { scope: "global".to_owned(), chord: "Ctrl+Shift+Z".to_owned() };
    bad_chord[0].steps[4].key_chord = Some("Ctrl+Shift+Z".to_owned());
    assert_eq!(harness.audit_journeys(&bad_chord).unwrap_err().code, "NS-ANTI-GAME");

    let mut bad_slot = harness.execute_reference_journeys().unwrap();
    bad_slot[0].steps[6].surface = WorkflowSurface::ContextActionStrip { slot: 6 };
    assert_eq!(harness.audit_journeys(&bad_slot).unwrap_err().code, "NS-ANTI-GAME");

    // Invalid form unit & non-positive tolerance produce 0 bus calls; unbound strip slot fails closed.
    let (mut bus, _) = harness.new_workflow_bus(demo_job(), false, false).unwrap();
    let bestfit = CommandId::parse("align.run_bestfit@1").unwrap();
    let def = harness.palette_index().get(&bestfit).unwrap();
    let eval = WorkflowPreconditionEvaluator { doc_open: true, doc_read_only: false, selection_count: 1 };
    let mut form = CommandForm::from_command_def(def, harness.quantity_catalog().clone()).unwrap();
    form.set_text("tolerance", "-0.0100").unwrap();
    form.set_unit("tolerance", "mm").unwrap();
    assert!(matches!(
        form.submit(&mut bus, harness.ui_text(), None, Some(&eval)),
        FormSubmitOutcome::ValidationFailed(_)
    ));
    assert!(bus.submitted_commands().is_empty());

    let strip = ContextActionStrip::from_projection("empty", harness.projection(), &[]);
    assert!(strip.invoke_slot(1, &mut bus).is_err());
    assert!(bus.submitted_commands().is_empty());

    // Kiosk suppression holds across all Platform::ALL.
    let chord = KeyChord::parse("Ctrl+Shift+B").unwrap();
    for platform in Platform::ALL {
        let km = fid_shell::Keymap::build(platform, Some(harness.palette_index()), harness.gui_actions()).unwrap();
        assert!(km.lookup(&KeyScope::Global, &chord, true).is_none());
    }
}

#[test]
fn neg6_tampered_package_or_wrong_member_count_or_digest_mismatch_rejected() {
    let harness = ShellWorkflowHarness::from_repo(&repo_root()).unwrap();

    // 1. 1-byte mid-buffer package tamper.
    let mut tampered = harness.execute_reference_journeys().unwrap();
    let mid = tampered[0].package_bytes.len() / 2;
    tampered[0].package_bytes[mid] ^= 0x01;
    assert_eq!(harness.audit_journeys(&tampered).unwrap_err().code, "NS-ANTI-GAME");

    // 2. Wrong verified_members count.
    let mut wrong_members = harness.execute_reference_journeys().unwrap();
    wrong_members[0].verified_members = 5;
    assert_eq!(harness.audit_journeys(&wrong_members).unwrap_err().code, "NS-ANTI-GAME");

    // 3. Non-zero CSV roundtrip mismatches.
    let mut csv_bad = harness.execute_reference_journeys().unwrap();
    csv_bad[0].csv_roundtrip_mismatches = 1;
    assert_eq!(harness.audit_journeys(&csv_bad).unwrap_err().code, "NS-ANTI-GAME");

    // 4. Claimed package_digest mismatch.
    let mut bad_digest = harness.execute_reference_journeys().unwrap();
    bad_digest[0].package_digest = format!("sha256:{}", "0".repeat(64));
    assert_eq!(harness.audit_journeys(&bad_digest).unwrap_err().code, "NS-ANTI-GAME");

    // 5. bus_last_committed_head mismatch vs journal_head.
    let mut bad_head = harness.execute_reference_journeys().unwrap();
    bad_head[1].bus_last_committed_head = Some(format!("sha256:{}", "f".repeat(64)));
    assert_eq!(harness.audit_journeys(&bad_head).unwrap_err().code, "NS-ANTI-GAME");

    // 6. Duplicate package_digest across JOB.ACC.01 and JOB.ACC.02.
    let mut dup_pkg = harness.execute_reference_journeys().unwrap();
    dup_pkg[1].package_bytes = dup_pkg[0].package_bytes.clone();
    dup_pkg[1].package_digest = dup_pkg[0].package_digest.clone();
    dup_pkg[1].journal_head = dup_pkg[0].journal_head.clone();
    dup_pkg[1].bus_last_committed_head = dup_pkg[0].bus_last_committed_head.clone();
    assert_eq!(harness.audit_journeys(&dup_pkg).unwrap_err().code, "NS-ANTI-GAME");
}

#[test]
fn neg7_shellbus_trace_divergence_rejected() {
    let harness = ShellWorkflowHarness::from_repo(&repo_root()).unwrap();

    // 1. Extra hidden command dispatched on ShellBus.
    let mut extra = harness.execute_reference_journeys().unwrap();
    extra[0].bus_submitted_commands.push("view.fit_all@1".to_owned());
    assert_eq!(harness.audit_journeys(&extra).unwrap_err().code, "NS-ANTI-GAME");

    // 2. Missing command in ShellBus history.
    let mut missing = harness.execute_reference_journeys().unwrap();
    missing[0].bus_submitted_commands.pop();
    assert_eq!(harness.audit_journeys(&missing).unwrap_err().code, "NS-ANTI-GAME");

    // 3. Reordered bus commands.
    let mut swapped = harness.execute_reference_journeys().unwrap();
    swapped[0].bus_submitted_commands.swap(0, 1);
    assert_eq!(harness.audit_journeys(&swapped).unwrap_err().code, "NS-ANTI-GAME");

    // 4. Non-success step outcome.
    let mut failed_step = harness.execute_reference_journeys().unwrap();
    failed_step[0].steps[2].outcome = "failed".to_owned();
    assert_eq!(harness.audit_journeys(&failed_step).unwrap_err().code, "NS-ANTI-GAME");
}

#[test]
fn neg8_missing_or_tampered_manifest_fails_closed() {
    let root = repo_root();

    // 1. Missing manifest -> NS-IO.
    let empty_root = TempDirGuard::create("missing-manifest");
    let err_missing = run_p4_ergonomics(empty_root.path()).expect_err("missing manifest must fail");
    assert_eq!(err_missing.code, "NS-IO");

    // 2. Tampered manifest-200.digest -> NS-ANTI-GAME.
    let bad_digest_root = TempDirGuard::create("tampered-digest");
    let pal_dir = bad_digest_root.path().join("fixtures").join("viz").join("palette");
    fs::create_dir_all(&pal_dir).unwrap();
    fs::copy(root.join(PALETTE_MANIFEST_REL), pal_dir.join("manifest-200.json")).unwrap();
    fs::copy(root.join(PALETTE_CATALOG_EN_REL), pal_dir.join("catalog-en.json")).unwrap();
    fs::write(pal_dir.join("manifest-200.digest"), format!("sha256:{}\n", "0".repeat(64))).unwrap();
    let err_digest = run_p4_ergonomics(bad_digest_root.path()).expect_err("tampered digest must fail");
    assert_eq!(err_digest.code, "NS-ANTI-GAME");

    // 3. Tampered manifest-200.json bytes against real manifest-200.digest -> NS-ANTI-GAME.
    let bad_manifest_root = TempDirGuard::create("tampered-manifest");
    let pal_dir2 = bad_manifest_root.path().join("fixtures").join("viz").join("palette");
    fs::create_dir_all(&pal_dir2).unwrap();
    let mut raw_manifest = fs::read_to_string(root.join(PALETTE_MANIFEST_REL)).unwrap();
    raw_manifest = raw_manifest.replace("Release FAI", "Release FAY");
    fs::write(pal_dir2.join("manifest-200.json"), raw_manifest).unwrap();
    fs::copy(root.join(PALETTE_MANIFEST_DIGEST_REL), pal_dir2.join("manifest-200.digest")).unwrap();
    fs::copy(root.join(PALETTE_CATALOG_EN_REL), pal_dir2.join("catalog-en.json")).unwrap();
    let err_tamper = run_p4_ergonomics(bad_manifest_root.path()).expect_err("tampered manifest must fail");
    assert_eq!(err_tamper.code, "NS-ANTI-GAME");
}

#[test]
fn ratchet_baseline_blocks_klm_regression_above_8() {
    let root = repo_root();
    let targets = load_targets(&root.join("benchmarks").join("targets.toml")).unwrap();
    let baseline = load_baseline_strict(&root.join("benchmarks").join("baseline.json")).unwrap();
    assert_eq!(
        baseline.floors.get("p4.workflow.max_klm_actions").copied(),
        Some(8.0),
        "live benchmarks/baseline.json must hold ratcheted KLM floor = 8"
    );

    let klm_target = targets
        .into_iter()
        .find(|t| t.id == "p4.workflow.max_klm_actions")
        .expect("p4.workflow.max_klm_actions target present");
    let regressed = vec![RawMetric {
        id: "p4.workflow.max_klm_actions".to_owned(),
        value: 9.0,
        unit: "actions".to_owned(),
        digest: format!("sha256:{}", "a".repeat(64)),
        detail: "simulated regression to 9 actions".to_owned(),
    }];

    let board = evaluate_scoreboard(std::slice::from_ref(&klm_target), &regressed, &baseline).unwrap();
    assert_eq!(board.ci_failures, vec!["p4.workflow.max_klm_actions".to_owned()]);
    assert_eq!(board.metrics[0].status, MetricStatus::FloorFailed);

    let ratchet_err = ratchet_baseline(&[klm_target], &board, &baseline).expect_err("ratchet must refuse regression");
    assert_eq!(ratchet_err.code, "NS-FLOOR-FAIL");
}

#[test]
fn cli_check_succeeds_from_non_repo_cwd() {
    let root = fs::canonicalize(repo_root()).unwrap();
    let scratch = TempDirGuard::create("cwd-check");
    let out_dir = scratch.path().join("ns-out");

    let output = Command::new(env!("CARGO_BIN_EXE_fid-northstar"))
        .current_dir(scratch.path())
        .arg("check")
        .arg("--repo-root")
        .arg(&root)
        .arg("--baseline")
        .arg(root.join("benchmarks").join("baseline.json"))
        .arg("--out")
        .arg(&out_dir)
        .output()
        .expect("spawn fid-northstar check from non-repo CWD");

    assert!(
        output.status.success(),
        "fid-northstar check from non-repo CWD failed (code={:?}):\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let md = fs::read_to_string(out_dir.join("SCOREBOARD.md")).unwrap();
    assert!(md.contains("Total metrics:** 34"), "unexpected total metrics summary:\n{md}");
    assert!(md.contains("CI-gated failures:** 0"), "unexpected CI failure summary:\n{md}");
    assert!(
        md.contains("| P4 | `p4.a11y.completeness_pct` | 100 % | 100 | 100 | yes | **MOONSHOT** |"),
        "expected P4 A11y MOONSHOT row:\n{md}"
    );
    assert!(
        md.contains("| P4 | `p4.workflow.max_klm_actions` | 8 actions | 8 | 8 | yes | **MOONSHOT** |"),
        "expected P4 KLM 8-action MOONSHOT row:\n{md}"
    );
}
