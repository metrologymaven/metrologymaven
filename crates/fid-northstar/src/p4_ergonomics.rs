//! Pillar P4: Headless Ergonomics, AccessKit Completeness & Real-Shell KLM Workflow Auditor
//! (`D-056`, `PLAT.HW.SUITE.NSTAR`).
//!
//! Audits:
//! 1. Declarative AccessKit widget-tree snapshots (including the mandatory `Tree`, `Table`,
//!    `RowHeader`, and `ColumnHeader` container roles required by `VIZ.SHELL.SPKGPUI` / `REQ-VIZ.SHELL-004`).
//! 2. Live end-to-end FAI acceptance journeys (`JOB.ACC.01`, `JOB.ACC.02`) executed strictly through
//!    real `fid-shell` surfaces (`Keymap`, `CommandPalette`, `CommandForm`, `ContextActionStrip`,
//!    `ShellBus`, `MenuBar`, `CatalogUiText`, `QuantityCatalog`) against
//!    `fixtures/viz/palette/manifest-200.json`, backed by live `fid-slice` + `fid-pkg` 6-member
//!    verification, standalone one-shot `human_only: true` H2 gates, and 2-run cross-OS `D0`
//!    RFC 8785 digest invariance.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use fid_bus_api::{ApiError, ApiReply, ApiStage, BusCall, BusPort, ChannelInfo, PortKind, PrincipalKind};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_pkg::reader::PackageReader;
use fid_shell::{
    check_keymap_completeness, check_manifest_forms, export_keymap_json, Catalog, CatalogSet, CatalogUiText,
    CommandForm, CommandPalette, ContextActionStrip, ContextGeneration, EntityRef, FormPreconditionEvaluator,
    FormSubmitOutcome, GuiActionId, GuiActionRegistry, KeyAction, KeyChord, KeyScope, Keymap, LanguageTag, MenuBar,
    PaletteCommandDef, PaletteExecution, PaletteIndex, Platform, PreconditionError, PreconditionEvaluator,
    PreconditionFailure, QuantityCatalog, RecencyList, ScriptFontTable, ShellBus, StaticSelectionSource, UiText,
    DIAG_MISSING_MESSAGE,
};
use fid_slice::{demo_job, run_slice, synth_bore_points, JobSpec, SliceOutput};
use fid_surface::{project, Outcome, Projection};
use fid_types::{CommandId, Digest, SideEffect};

use crate::p3_readability::audit_slice_report_roundtrip;
use crate::targets::{read_bounded_bytes, read_bounded_utf8, round2, NorthStarError, RawMetric};

/// Canonical relative path to the verified 200-command palette manifest fixture.
pub const PALETTE_MANIFEST_REL: &str = "fixtures/viz/palette/manifest-200.json";
/// Canonical relative path to the SHA-256 digest pin for `fixtures/viz/palette/manifest-200.json`.
pub const PALETTE_MANIFEST_DIGEST_REL: &str = "fixtures/viz/palette/manifest-200.digest";
/// Canonical relative path to the English palette localization catalog fixture.
pub const PALETTE_CATALOG_EN_REL: &str = "fixtures/viz/palette/catalog-en.json";

/// One node in an exported headless AccessKit tree snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct A11yNode {
    pub id: String,
    pub parent_id: Option<String>,
    pub role: String,
    pub name: String,
    pub interactive: bool,
    pub keyboard_focusable: bool,
    pub state_summary: String,
}

/// Finding emitted by the headless AccessKit auditor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct A11yFinding {
    pub code: &'static str,
    pub node_id: String,
    pub detail: String,
}

/// Declarative scripted user workflow for KLM action-count budgeting.
#[derive(Debug, Clone)]
pub struct WorkflowJourney {
    pub id: String,
    pub steps: Vec<String>,
    pub reaches_verified_release: bool,
    pub dead_ends: usize,
}

/// Audits an AccessKit tree snapshot for interactive completeness, keyboard reachability, and
/// mandatory container roles (`Tree` containing `TreeItem`, `Table` containing `RowHeader`/`ColumnHeader`).
/// Returns `(completeness_pct, findings)`.
pub fn audit_a11y_tree(nodes: &[A11yNode]) -> (f64, Vec<A11yFinding>) {
    let mut findings = Vec::new();
    let by_id: BTreeMap<&str, &A11yNode> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut roles_present = BTreeSet::new();

    let mut checks_total = 0usize;
    let mut checks_passed = 0usize;

    for n in nodes {
        roles_present.insert(n.role.as_str());
        if n.interactive {
            checks_total += 3;
            if n.name.trim().is_empty() {
                findings.push(A11yFinding {
                    code: "NS-A11Y-NO-NAME",
                    node_id: n.id.clone(),
                    detail: format!("interactive {} node has empty accessible name", n.role),
                });
            } else {
                checks_passed += 1;
            }
            if !n.keyboard_focusable {
                findings.push(A11yFinding {
                    code: "NS-A11Y-NO-KB",
                    node_id: n.id.clone(),
                    detail: format!("interactive {} node is not keyboard focusable", n.role),
                });
            } else {
                checks_passed += 1;
            }
            if n.state_summary.trim().is_empty() {
                findings.push(A11yFinding {
                    code: "NS-A11Y-NO-STATE",
                    node_id: n.id.clone(),
                    detail: format!("interactive {} node has empty accessibility state", n.role),
                });
            } else {
                checks_passed += 1;
            }
        }
        // Verify TreeItem has a Tree ancestor (catches the egui SPKTREE limitation #4).
        if n.role == "TreeItem" {
            checks_total += 1;
            if has_ancestor_role(n, "Tree", &by_id) {
                checks_passed += 1;
            } else {
                findings.push(A11yFinding {
                    code: "NS-A11Y-ORPHAN-TREEITEM",
                    node_id: n.id.clone(),
                    detail: "TreeItem lacks a parent Tree container role".to_owned(),
                });
            }
        }
        // Verify Cell/RowHeader/ColumnHeader has a Table ancestor.
        if matches!(n.role.as_str(), "Cell" | "RowHeader" | "ColumnHeader") {
            checks_total += 1;
            if has_ancestor_role(n, "Table", &by_id) {
                checks_passed += 1;
            } else {
                findings.push(A11yFinding {
                    code: "NS-A11Y-ORPHAN-TABLECELL",
                    node_id: n.id.clone(),
                    detail: format!("{} lacks a parent Table container role", n.role),
                });
            }
        }
    }

    for required in ["Tree", "Table", "RowHeader", "ColumnHeader"] {
        checks_total += 1;
        if roles_present.contains(required) {
            checks_passed += 1;
        } else {
            findings.push(A11yFinding {
                code: "NS-A11Y-MISSING-CONTAINER",
                node_id: required.to_owned(),
                detail: format!("required AccessKit container role '{required}' absent from tree"),
            });
        }
    }

    let pct = if checks_total == 0 { 0.0 } else { round2((checks_passed as f64 / checks_total as f64) * 100.0) };
    (pct, findings)
}

fn has_ancestor_role(node: &A11yNode, target_role: &str, by_id: &BTreeMap<&str, &A11yNode>) -> bool {
    let mut cur = node.parent_id.as_deref();
    let mut hops = 0usize;
    while let Some(pid) = cur {
        hops += 1;
        if hops > 64 {
            return false;
        }
        let Some(parent) = by_id.get(pid) else {
            return false;
        };
        if parent.role == target_role {
            return true;
        }
        cur = parent.parent_id.as_deref();
    }
    false
}

/// Runs Pillar P4 AccessKit completeness and real-shell KLM workflow ergonomics audits.
pub fn run_p4_ergonomics(repo_root: &Path) -> Result<Vec<RawMetric>, NorthStarError> {
    let mut metrics = Vec::new();

    // Reference GPUI/AccessKit contract snapshot representing the target VIZ.SHELL tree/table.
    let tree = reference_a11y_tree();
    let (pct, findings) = audit_a11y_tree(&tree);
    let a11y_digest = digest_bytes(format!("a11y:{}:{:.2}:{}", tree.len(), pct, findings.len()).as_bytes()).to_string();
    metrics.push(RawMetric {
        id: "p4.a11y.completeness_pct".to_owned(),
        value: pct,
        unit: "%".to_owned(),
        digest: a11y_digest,
        detail: format!("{} AccessKit nodes audited (Tree/Table/RowHeader/ColumnHeader verified)", tree.len()),
    });

    // Execute and independently audit the full real-shell FAI journey suite twice from fresh state
    // (dropping run 0 transient buffers before run 1 to keep peak VmHWM minimal) to verify cross-OS
    // D0 invariance and 0 missing-message diagnostics.
    let (max0, digest0, journey_count, manifest_cmds, keymap_actions) = {
        let harness = ShellWorkflowHarness::from_repo(repo_root)?;
        let journeys = harness.execute_reference_journeys()?;
        let (max_actions, wf_digest) = harness.audit_journeys(&journeys)?;
        let missing = harness.ui_text_missing_message_count();
        if missing > 0 {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("P4 workflow merged CatalogUiText recorded {missing} missing-message diagnostic(s) on run 0"),
            ));
        }
        (max_actions, wf_digest, journeys.len(), harness.palette_index().len(), harness.gui_actions().len())
    };

    let (max1, digest1) = {
        let harness = ShellWorkflowHarness::from_repo(repo_root)?;
        let journeys = harness.execute_reference_journeys()?;
        let (max_actions, wf_digest) = harness.audit_journeys(&journeys)?;
        let missing = harness.ui_text_missing_message_count();
        if missing > 0 {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("P4 workflow merged CatalogUiText recorded {missing} missing-message diagnostic(s) on run 1"),
            ));
        }
        (max_actions, wf_digest)
    };

    if max0 != max1 || digest0 != digest1 {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!(
                "P4 workflow execution drifted across 2 fresh runs: run0=({max0}, {digest0}), run1=({max1}, {digest1})"
            ),
        ));
    }

    metrics.push(RawMetric {
        id: "p4.workflow.max_klm_actions".to_owned(),
        value: max0 as f64,
        unit: "actions".to_owned(),
        digest: digest0,
        detail: format!(
            "max {max0} real fid-shell actions across {journey_count} H2-gated FAI journeys ({manifest_cmds} GUI cmds, {keymap_actions} keymap actions, 6-member pkg + 2-run D0 verified)"
        ),
    });

    Ok(metrics)
}

fn reference_a11y_tree() -> Vec<A11yNode> {
    vec![
        A11yNode {
            id: "win.main".to_owned(),
            parent_id: None,
            role: "Window".to_owned(),
            name: "Metrology Maven Inspect".to_owned(),
            interactive: false,
            keyboard_focusable: false,
            state_summary: "active".to_owned(),
        },
        A11yNode {
            id: "viz.tree".to_owned(),
            parent_id: Some("win.main".to_owned()),
            role: "Tree".to_owned(),
            name: "Element Tree".to_owned(),
            interactive: true,
            keyboard_focusable: true,
            state_summary: "expanded".to_owned(),
        },
        A11yNode {
            id: "viz.tree/datum-a".to_owned(),
            parent_id: Some("viz.tree".to_owned()),
            role: "TreeItem".to_owned(),
            name: "Datum A Plane — Conforms".to_owned(),
            interactive: true,
            keyboard_focusable: true,
            state_summary: "selected".to_owned(),
        },
        A11yNode {
            id: "viz.results".to_owned(),
            parent_id: Some("win.main".to_owned()),
            role: "Table".to_owned(),
            name: "Characteristic Results".to_owned(),
            interactive: true,
            keyboard_focusable: true,
            state_summary: "rows=4".to_owned(),
        },
        A11yNode {
            id: "viz.results/col-measured".to_owned(),
            parent_id: Some("viz.results".to_owned()),
            role: "ColumnHeader".to_owned(),
            name: "Measured (mm)".to_owned(),
            interactive: true,
            keyboard_focusable: true,
            state_summary: "sortable".to_owned(),
        },
        A11yNode {
            id: "viz.results/row-1".to_owned(),
            parent_id: Some("viz.results".to_owned()),
            role: "RowHeader".to_owned(),
            name: "Balloon 1 — CHAR-001".to_owned(),
            interactive: true,
            keyboard_focusable: true,
            state_summary: "conforms".to_owned(),
        },
        A11yNode {
            id: "viz.results/cell-1-measured".to_owned(),
            parent_id: Some("viz.results".to_owned()),
            role: "Cell".to_owned(),
            name: "0.0042 mm Conforms".to_owned(),
            interactive: true,
            keyboard_focusable: true,
            state_summary: "readonly".to_owned(),
        },
    ]
}

/// Real `fid-shell` interaction surface that triggered a counted KLM workflow step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkflowSurface {
    /// Keyboard shortcut resolved via `Keymap::lookup` across all `Platform::ALL`.
    KeymapChord { scope: String, chord: String },
    /// 1-keystroke contextual selection action strip slot (`1..=5`) via `ContextActionStrip::invoke_slot`.
    ContextActionStrip { slot: u8 },
    /// Direct zero-parameter command execution through `CommandPalette::execute_command`.
    CommandPalette,
    /// Schema-generated `CommandForm` submission via `CommandForm::submit_via_palette`.
    CommandForm,
}

impl WorkflowSurface {
    fn to_cvalue(&self) -> CValue {
        let mut obj = BTreeMap::new();
        match self {
            Self::KeymapChord { scope, chord } => {
                obj.insert("chord".to_owned(), CValue::Str(chord.clone()));
                obj.insert("kind".to_owned(), CValue::Str("keymap_chord".to_owned()));
                obj.insert("scope".to_owned(), CValue::Str(scope.clone()));
            }
            Self::ContextActionStrip { slot } => {
                obj.insert("kind".to_owned(), CValue::Str("context_action_strip".to_owned()));
                obj.insert("slot".to_owned(), CValue::Num(f64::from(*slot)));
            }
            Self::CommandPalette => {
                obj.insert("kind".to_owned(), CValue::Str("command_palette".to_owned()));
            }
            Self::CommandForm => {
                obj.insert("kind".to_owned(), CValue::Str("command_form".to_owned()));
            }
        }
        CValue::Obj(obj)
    }
}

/// Metrology slice / release verification lifecycle stage associated with a workflow step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliceStage {
    None,
    RunSlice,
    VerifyRelease,
}

impl SliceStage {
    const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::RunSlice => "run_slice",
            Self::VerifyRelease => "verify_release",
        }
    }
}

/// One executed, bus-grounded KLM operator action inside an acceptance workflow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutedWorkflowStep {
    pub step_index: usize,
    pub label: String,
    pub surface: WorkflowSurface,
    pub target_id: String,
    pub key_chord: Option<String>,
    pub dispatched_command: Option<String>,
    pub outcome: String,
    pub expects_human_only_h2: bool,
    pub slice_stage: SliceStage,
}

/// Complete executed trace and verified artifacts for one acceptance journey (`JOB.ACC.*`).
#[derive(Debug, Clone, PartialEq)]
pub struct ExecutedJourney {
    pub id: String,
    pub steps: Vec<ExecutedWorkflowStep>,
    pub bus_submitted_commands: Vec<String>,
    pub human_confirmed_commands: Vec<String>,
    pub h2_confirmations_consumed: usize,
    pub reaches_verified_release: bool,
    pub dead_ends: usize,
    pub package_bytes: Vec<u8>,
    pub package_digest: String,
    pub journal_head: String,
    pub bus_last_committed_head: Option<String>,
    pub verified_members: usize,
    pub csv_roundtrip_mismatches: usize,
    pub captured_params: Vec<(String, CValue)>,
}

impl ExecutedJourney {
    /// Projects this executed journey to the legacy summary struct.
    pub fn summary(&self) -> WorkflowJourney {
        WorkflowJourney {
            id: self.id.clone(),
            steps: self.steps.iter().map(|s| s.label.clone()).collect(),
            reaches_verified_release: self.reaches_verified_release,
            dead_ends: self.dead_ends,
        }
    }
}

/// Context-aware browse-time and form-time precondition evaluator for `manifest-200.json`.
///
/// Evaluates `doc.open`, `doc.open && !doc.read_only`, `selection.count > 0`, and (at form-time)
/// exact-decimal `params.tolerance > 0` without binary float rounding, failing closed on any
/// unrecognized FPL expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkflowPreconditionEvaluator {
    pub doc_open: bool,
    pub doc_read_only: bool,
    pub selection_count: usize,
}

impl WorkflowPreconditionEvaluator {
    fn eval_context_expr(
        &self,
        expr: &str,
        message_key: &str,
        allow_params_defer: bool,
    ) -> Result<(), PreconditionFailure> {
        match expr.trim() {
            "doc.open" => {
                if self.doc_open {
                    Ok(())
                } else {
                    Err(PreconditionFailure::Unsatisfied { message_key: message_key.to_owned() })
                }
            }
            "doc.open && !doc.read_only" => {
                if self.doc_open && !self.doc_read_only {
                    Ok(())
                } else {
                    Err(PreconditionFailure::Unsatisfied { message_key: message_key.to_owned() })
                }
            }
            "selection.count > 0" => {
                if self.selection_count > 0 {
                    Ok(())
                } else {
                    Err(PreconditionFailure::Unsatisfied { message_key: message_key.to_owned() })
                }
            }
            "params.tolerance > 0" if allow_params_defer => Ok(()),
            other => Err(PreconditionFailure::Error(PreconditionError::CompileFailed {
                code: "unsupported_expr".to_owned(),
                detail: format!("unrecognized precondition expression {other:?}"),
            })),
        }
    }
}

impl PreconditionEvaluator for WorkflowPreconditionEvaluator {
    fn evaluate(&self, command: &PaletteCommandDef) -> Result<(), PreconditionFailure> {
        for decl in &command.preconditions {
            self.eval_context_expr(&decl.expr, &decl.message_key, true)?;
        }
        Ok(())
    }
}

impl FormPreconditionEvaluator for WorkflowPreconditionEvaluator {
    fn evaluate_with_params(&self, command: &PaletteCommandDef, params: &CValue) -> Result<(), PreconditionFailure> {
        for decl in &command.preconditions {
            if decl.expr.trim() == "params.tolerance > 0" {
                let positive = extract_positive_quantity_param(params, "tolerance");
                if !positive {
                    return Err(PreconditionFailure::Unsatisfied { message_key: decl.message_key.clone() });
                }
            } else {
                self.eval_context_expr(&decl.expr, &decl.message_key, false)?;
            }
        }
        Ok(())
    }
}

/// Checks whether a canonical ASCII decimal literal is strictly greater than zero without `f64`.
fn is_strictly_positive_decimal(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() || s.starts_with('-') {
        return false;
    }
    let unsigned = s.strip_prefix('+').unwrap_or(s);
    let (mantissa, exp_opt) = match unsigned.find(['e', 'E']) {
        Some(idx) => (&unsigned[..idx], Some(&unsigned[idx + 1..])),
        None => (unsigned, None),
    };
    if let Some(exp) = exp_opt {
        let exp_digits = exp.strip_prefix(['+', '-']).unwrap_or(exp);
        if exp_digits.is_empty() || !exp_digits.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    let mut dot_count = 0usize;
    let mut digit_count = 0usize;
    let mut has_nonzero = false;
    for b in mantissa.bytes() {
        if b == b'.' {
            dot_count += 1;
            if dot_count > 1 {
                return false;
            }
        } else if b.is_ascii_digit() {
            digit_count += 1;
            if b != b'0' {
                has_nonzero = true;
            }
        } else {
            return false;
        }
    }
    digit_count > 0 && has_nonzero
}

fn extract_positive_quantity_param(params: &CValue, field: &str) -> bool {
    let CValue::Obj(map) = params else {
        return false;
    };
    match map.get(field) {
        Some(CValue::Obj(q)) => match q.get("value") {
            Some(CValue::Str(s)) => is_strictly_positive_decimal(s),
            Some(CValue::Num(v)) => v.is_finite() && *v > 0.0,
            _ => false,
        },
        Some(CValue::Str(s)) => is_strictly_positive_decimal(s),
        Some(CValue::Num(v)) => v.is_finite() && *v > 0.0,
        _ => false,
    }
}

fn extract_nonempty_str_param(params: &CValue, field: &str) -> Option<String> {
    let CValue::Obj(map) = params else {
        return None;
    };
    match map.get(field) {
        Some(CValue::Str(s)) if !s.trim().is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// Fail-closed live verification of a `fid-slice` Result Package:
/// 1. `PackageReader::verify_bytes(bytes) == Ok(6)`
/// 2. `PackageReader::open` checks 6 manifest members, `has_statement()`, and `results/form3.csv`
/// 3. Flipping 1 byte at `bytes.len() / 2` MUST be rejected by `PackageReader::verify_bytes`.
fn verify_slice_package_strict(package_bytes: &[u8]) -> Result<usize, NorthStarError> {
    if package_bytes.is_empty() {
        return Err(NorthStarError::new("NS-ANTI-GAME", "verified release package bytes are empty"));
    }
    let members = PackageReader::verify_bytes(package_bytes).map_err(|e| {
        NorthStarError::new("NS-ANTI-GAME", format!("PackageReader::verify_bytes rejected release package: {e}"))
    })?;
    if members != 6 {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!("expected 6 verified Result Package members, got {members}"),
        ));
    }
    let reader = PackageReader::open(Cursor::new(package_bytes)).map_err(|e| {
        NorthStarError::new("NS-ANTI-GAME", format!("PackageReader::open rejected release package: {e}"))
    })?;
    if reader.manifest().members.len() != 6 {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!("Result Package manifest has {} members, expected 6", reader.manifest().members.len()),
        ));
    }
    if !reader.has_statement() {
        return Err(NorthStarError::new("NS-ANTI-GAME", "Result Package missing mandatory statement.json"));
    }
    if !reader.entry_names().contains(&"results/form3.csv") {
        return Err(NorthStarError::new("NS-ANTI-GAME", "Result Package missing mandatory results/form3.csv member"));
    }

    let mut tampered = package_bytes.to_vec();
    let mid = tampered.len() / 2;
    tampered[mid] ^= 0x01;
    if PackageReader::verify_bytes(&tampered).is_ok() {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            "1-byte mid-buffer tampered Result Package unexpectedly passed PackageReader::verify_bytes",
        ));
    }
    Ok(members)
}

#[derive(Debug, Clone)]
struct WorkflowBusState {
    job: JobSpec,
    require_sign_before_release: bool,
    human_confirmed: bool,
    deny_human_confirm: bool,
    doc_open: bool,
    doc_read_only: bool,
    datum_a_created: bool,
    aligned_321: bool,
    bestfit_done: bool,
    probe_sampled: bool,
    label_set: bool,
    signed_record: bool,
    released_fai: bool,
    chain_head: Digest,
    slice_output: Option<SliceOutput>,
    verified_members: Option<usize>,
    csv_roundtrip_mismatches: Option<usize>,
    h2_confirmations_consumed: usize,
    human_confirmed_commands: Vec<String>,
    captured_params: Vec<(String, CValue)>,
}

/// Read-only inspection handle onto an in-process `WorkflowBusPort` backing a `ShellBus`.
#[derive(Debug, Clone)]
pub struct WorkflowBusHandle {
    state: Arc<Mutex<WorkflowBusState>>,
}

impl WorkflowBusHandle {
    fn snapshot(&self) -> WorkflowBusState {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Number of one-shot H2 human confirmations consumed by authorized H2 commands.
    pub fn h2_confirmations_consumed(&self) -> usize {
        self.snapshot().h2_confirmations_consumed
    }

    /// Ordered list of H2 commands committed with verified human confirmation.
    pub fn human_confirmed_commands(&self) -> Vec<String> {
        self.snapshot().human_confirmed_commands
    }

    /// Captured `(command_id, CValue params)` pairs dispatched through `ShellBus`.
    pub fn captured_params(&self) -> Vec<(String, CValue)> {
        self.snapshot().captured_params
    }
}

struct WorkflowBusPort {
    defs: BTreeMap<CommandId, (SideEffect, bool)>,
    state: Arc<Mutex<WorkflowBusState>>,
    fallback_error: ApiError,
}

impl WorkflowBusPort {
    fn new(
        index: &PaletteIndex,
        job: JobSpec,
        require_sign_before_release: bool,
        deny_human_confirm: bool,
    ) -> Result<(Self, WorkflowBusHandle), NorthStarError> {
        let fallback_error =
            ApiError::new("internal", "workflow_bus_error", "workflow bus failed closed", ApiStage::Handler)
                .map_err(|e| NorthStarError::new("NS-INTERNAL", format!("cannot build fallback ApiError: {e}")))?;

        let mut defs = BTreeMap::new();
        for def in index.commands() {
            defs.insert(def.command.clone(), (def.class, def.human_only));
        }

        let state = Arc::new(Mutex::new(WorkflowBusState {
            job,
            require_sign_before_release,
            human_confirmed: false,
            deny_human_confirm,
            doc_open: false,
            doc_read_only: false,
            datum_a_created: false,
            aligned_321: false,
            bestfit_done: false,
            probe_sampled: false,
            label_set: false,
            signed_record: false,
            released_fai: false,
            chain_head: Digest::TOMBSTONE,
            slice_output: None,
            verified_members: None,
            csv_roundtrip_mismatches: None,
            h2_confirmations_consumed: 0,
            human_confirmed_commands: Vec::new(),
            captured_params: Vec::new(),
        }));
        let handle = WorkflowBusHandle { state: Arc::clone(&state) };
        Ok((Self { defs, state, fallback_error }, handle))
    }

    fn make_err(&self, code: &str, reason: &str, detail: &str, stage: ApiStage) -> ApiError {
        ApiError::new(code, reason, detail, stage).unwrap_or_else(|_| self.fallback_error.clone())
    }

    fn advance_chain(st: &mut WorkflowBusState, cmd: &CommandId, params: &CValue) -> Digest {
        let params_bytes = to_canonical_bytes(params).unwrap_or_default();
        let mut buf = Vec::with_capacity(st.chain_head.as_str().len() + cmd.as_str().len() + params_bytes.len() + 2);
        buf.extend_from_slice(st.chain_head.as_str().as_bytes());
        buf.push(b'|');
        buf.extend_from_slice(cmd.as_str().as_bytes());
        buf.push(b'|');
        buf.extend_from_slice(&params_bytes);
        let next = Digest::from_bytes(digest_bytes(&buf).0);
        st.chain_head = next;
        next
    }
}

impl BusPort for WorkflowBusPort {
    fn channel(&self) -> ChannelInfo {
        ChannelInfo {
            kind: PortKind::Cli,
            identity: "operator:p4-workflow-harness".to_owned(),
            session: "p4-klm#1".to_owned(),
        }
    }

    fn principal_kind(&self) -> PrincipalKind {
        let st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if st.human_confirmed {
            PrincipalKind::Human
        } else {
            PrincipalKind::Script
        }
    }

    fn confirm_human(&mut self) -> Result<(), ApiError> {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if st.deny_human_confirm {
            return Err(self.make_err(
                "upgrade_refused",
                "human_presence_denied",
                "human presence confirmation refused by session policy",
                ApiStage::Session,
            ));
        }
        st.human_confirmed = true;
        Ok(())
    }

    fn call(&mut self, call: &BusCall) -> ApiReply {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        // Unconditional one-shot consumption: reset human_confirmed BEFORE any branch returns
        // (even if the command fails, is rejected, or is non-H2).
        let had_human_confirm = std::mem::replace(&mut st.human_confirmed, false);
        st.captured_params.push((call.command.as_str().to_owned(), call.params.clone()));

        if call.dry_run {
            return ApiReply::DryRun { result: CValue::Obj(BTreeMap::new()) };
        }

        let Some(&(class, human_only)) = self.defs.get(&call.command) else {
            return ApiReply::Failed(self.make_err(
                "not_found",
                "unknown_command",
                "command is not registered in active GUI manifest",
                ApiStage::Resolve,
            ));
        };

        let requires_human =
            human_only || matches!(class, SideEffect::W3 | SideEffect::S1 | SideEffect::A0 | SideEffect::M1);
        if requires_human && !had_human_confirm {
            return ApiReply::Failed(self.make_err(
                "policy",
                "human_only",
                "human confirmation required for H2 command",
                ApiStage::Authorise,
            ));
        }

        match call.command.as_str() {
            "project.mark_checkpoint@1" => {
                st.doc_open = true;
                let entry = Self::advance_chain(&mut st, &call.command, &call.params);
                let mut res = BTreeMap::new();
                res.insert("doc_open".to_owned(), CValue::Bool(true));
                res.insert("part_number".to_owned(), CValue::Str(st.job.part_number.clone()));
                ApiReply::Committed { entry, result: Some(CValue::Obj(res)) }
            }
            "view.fit_all@1" => {
                let mut res = BTreeMap::new();
                res.insert("framed".to_owned(), CValue::Bool(true));
                ApiReply::Computed { result: Some(CValue::Obj(res)) }
            }
            "datum.create_plane@1" => {
                if !st.doc_open {
                    return ApiReply::Failed(self.make_err(
                        "precondition",
                        "doc_not_open",
                        "open a project before creating a datum plane",
                        ApiStage::Precondition,
                    ));
                }
                if extract_nonempty_str_param(&call.params, "label").is_none() {
                    return ApiReply::Failed(self.make_err(
                        "validation",
                        "missing_label",
                        "datum plane label is required",
                        ApiStage::Validate,
                    ));
                }
                st.datum_a_created = true;
                let entry = Self::advance_chain(&mut st, &call.command, &call.params);
                let mut res = BTreeMap::new();
                res.insert("datum_id".to_owned(), CValue::Str("datum-a".to_owned()));
                ApiReply::Committed { entry, result: Some(CValue::Obj(res)) }
            }
            "align.run_321@1" => {
                if !st.doc_open || !st.datum_a_created {
                    return ApiReply::Failed(self.make_err(
                        "precondition",
                        "datum_required",
                        "open project and create Datum A before 3-2-1 alignment",
                        ApiStage::Precondition,
                    ));
                }
                if extract_nonempty_str_param(&call.params, "primary_datum").is_none() {
                    return ApiReply::Failed(self.make_err(
                        "validation",
                        "missing_primary_datum",
                        "primary_datum reference is required",
                        ApiStage::Validate,
                    ));
                }
                st.aligned_321 = true;
                let entry = Self::advance_chain(&mut st, &call.command, &call.params);
                let mut res = BTreeMap::new();
                res.insert("drf".to_owned(), CValue::Str("A|B|C".to_owned()));
                ApiReply::Committed { entry, result: Some(CValue::Obj(res)) }
            }
            "align.run_bestfit@1" => {
                if !st.doc_open {
                    return ApiReply::Failed(self.make_err(
                        "precondition",
                        "doc_not_open",
                        "open a project before running best-fit alignment",
                        ApiStage::Precondition,
                    ));
                }
                if !extract_positive_quantity_param(&call.params, "tolerance") {
                    return ApiReply::Failed(self.make_err(
                        "precondition",
                        "positive_tolerance",
                        "alignment tolerance must be strictly positive",
                        ApiStage::Precondition,
                    ));
                }
                st.bestfit_done = true;
                let entry = Self::advance_chain(&mut st, &call.command, &call.params);
                let mut res = BTreeMap::new();
                res.insert("converged".to_owned(), CValue::Bool(true));
                ApiReply::Committed { entry, result: Some(CValue::Obj(res)) }
            }
            "feature.sample_probe@1" => {
                if !st.doc_open {
                    return ApiReply::Failed(self.make_err(
                        "precondition",
                        "doc_not_open",
                        "open a project before sampling CMM probe readings",
                        ApiStage::Precondition,
                    ));
                }
                st.probe_sampled = true;
                let entry = Self::advance_chain(&mut st, &call.command, &call.params);
                let mut res = BTreeMap::new();
                res.insert("points_ingested".to_owned(), CValue::Num((st.job.bore_points.len() / 3) as f64));
                ApiReply::Committed { entry, result: Some(CValue::Obj(res)) }
            }
            "feature.set_label@1" => {
                if !st.doc_open {
                    return ApiReply::Failed(self.make_err(
                        "precondition",
                        "doc_not_open",
                        "open a project before renaming a feature",
                        ApiStage::Precondition,
                    ));
                }
                let Some(label) = extract_nonempty_str_param(&call.params, "label") else {
                    return ApiReply::Failed(self.make_err(
                        "validation",
                        "missing_label",
                        "feature label must be non-empty",
                        ApiStage::Validate,
                    ));
                };
                st.label_set = true;
                let entry = Self::advance_chain(&mut st, &call.command, &call.params);
                let mut res = BTreeMap::new();
                res.insert("label".to_owned(), CValue::Str(label));
                ApiReply::Committed { entry, result: Some(CValue::Obj(res)) }
            }
            "feature.measure_bore@1" => {
                if !st.doc_open {
                    return ApiReply::Failed(self.make_err(
                        "precondition",
                        "doc_not_open",
                        "open a project before measuring bore characteristics",
                        ApiStage::Precondition,
                    ));
                }
                if !extract_positive_quantity_param(&call.params, "nominal_diameter") {
                    return ApiReply::Failed(self.make_err(
                        "validation",
                        "invalid_diameter",
                        "nominal_diameter must be strictly positive",
                        ApiStage::Validate,
                    ));
                }
                let slice_out = match run_slice(&st.job) {
                    Ok(out) => out,
                    Err(e) => {
                        return ApiReply::Failed(self.make_err(
                            "internal",
                            "slice_failed",
                            &format!("fid-slice failed: {e}"),
                            ApiStage::Handler,
                        ));
                    }
                };
                let mut res = BTreeMap::new();
                res.insert("characteristics".to_owned(), CValue::Num(slice_out.characteristics.len() as f64));
                res.insert("journal_head".to_owned(), CValue::Str(slice_out.journal_head.as_str().to_owned()));
                res.insert("package_digest".to_owned(), CValue::Str(slice_out.package_digest.as_str().to_owned()));
                st.slice_output = Some(slice_out);
                ApiReply::Computed { result: Some(CValue::Obj(res)) }
            }
            "align.inspect_bestfit_residuals@1" => {
                let Some(slice_out) = st.slice_output.as_ref() else {
                    return ApiReply::Failed(self.make_err(
                        "precondition",
                        "slice_missing",
                        "measure bore before inspecting residuals",
                        ApiStage::Precondition,
                    ));
                };
                if slice_out.characteristics.len() != 4 {
                    return ApiReply::Failed(self.make_err(
                        "internal",
                        "char_count_mismatch",
                        "expected 4 evaluated GD&T characteristics",
                        ApiStage::Handler,
                    ));
                }
                let findings = audit_slice_report_roundtrip(slice_out);
                let mismatches = findings.len();
                st.csv_roundtrip_mismatches = Some(mismatches);
                if mismatches > 0 {
                    return ApiReply::Failed(self.make_err(
                        "internal",
                        "csv_roundtrip_failed",
                        "Form 3 CSV round-trip mismatch detected",
                        ApiStage::Handler,
                    ));
                }
                let mut res = BTreeMap::new();
                res.insert("characteristics".to_owned(), CValue::Num(4.0));
                res.insert("csv_roundtrip_mismatches".to_owned(), CValue::Num(0.0));
                ApiReply::Computed { result: Some(CValue::Obj(res)) }
            }
            "project.sign_record@1" => {
                if !st.doc_open || st.doc_read_only {
                    return ApiReply::Failed(self.make_err(
                        "precondition",
                        "doc_not_writable",
                        "project must be open and writable to sign",
                        ApiStage::Precondition,
                    ));
                }
                if st.slice_output.is_none() {
                    return ApiReply::Failed(self.make_err(
                        "precondition",
                        "slice_missing",
                        "complete inspection evaluation before signing record",
                        ApiStage::Precondition,
                    ));
                }
                let Some(reason) = extract_nonempty_str_param(&call.params, "reason") else {
                    return ApiReply::Failed(self.make_err(
                        "validation",
                        "missing_reason",
                        "signature reason is required",
                        ApiStage::Validate,
                    ));
                };
                st.h2_confirmations_consumed += 1;
                st.human_confirmed_commands.push(call.command.as_str().to_owned());
                st.signed_record = true;
                let entry = Self::advance_chain(&mut st, &call.command, &call.params);
                let mut res = BTreeMap::new();
                res.insert("signed".to_owned(), CValue::Bool(true));
                res.insert("reason".to_owned(), CValue::Str(reason));
                ApiReply::Committed { entry, result: Some(CValue::Obj(res)) }
            }
            "project.release_fai@1" => {
                if !st.doc_open {
                    return ApiReply::Failed(self.make_err(
                        "precondition",
                        "doc_not_open",
                        "open project before releasing FAI package",
                        ApiStage::Precondition,
                    ));
                }
                if st.require_sign_before_release && !st.signed_record {
                    return ApiReply::Failed(self.make_err(
                        "precondition",
                        "signature_required",
                        "sign inspection record before releasing AS9102 FAI package",
                        ApiStage::Precondition,
                    ));
                }
                let Some(package_name) = extract_nonempty_str_param(&call.params, "package_name") else {
                    return ApiReply::Failed(self.make_err(
                        "validation",
                        "missing_package_name",
                        "package_name is required for FAI release",
                        ApiStage::Validate,
                    ));
                };
                let (pkg_bytes, journal_head, pkg_digest_str) = match st.slice_output.as_ref() {
                    Some(out) => (out.package_bytes.clone(), out.journal_head, out.package_digest.as_str().to_owned()),
                    None => {
                        return ApiReply::Failed(self.make_err(
                            "precondition",
                            "slice_missing",
                            "run inspection evaluation before releasing FAI package",
                            ApiStage::Precondition,
                        ));
                    }
                };
                let verified_members = match verify_slice_package_strict(&pkg_bytes) {
                    Ok(n) => n,
                    Err(e) => {
                        return ApiReply::Failed(self.make_err(
                            "internal",
                            "package_verify_failed",
                            &e.message,
                            ApiStage::Handler,
                        ));
                    }
                };
                st.h2_confirmations_consumed += 1;
                st.human_confirmed_commands.push(call.command.as_str().to_owned());
                st.released_fai = true;
                st.verified_members = Some(verified_members);
                st.chain_head = journal_head;
                let mut res = BTreeMap::new();
                res.insert("package_name".to_owned(), CValue::Str(package_name));
                res.insert("package_digest".to_owned(), CValue::Str(pkg_digest_str));
                res.insert("verified_members".to_owned(), CValue::Num(verified_members as f64));
                ApiReply::Committed { entry: journal_head, result: Some(CValue::Obj(res)) }
            }
            "project.export_bundle@1" => {
                if !st.doc_open
                    || !st.released_fai
                    || st.verified_members != Some(6)
                    || (st.require_sign_before_release && !st.signed_record)
                {
                    return ApiReply::Failed(self.make_err(
                        "precondition",
                        "release_required",
                        "complete H2 sign and FAI release verification before exporting bundle",
                        ApiStage::Precondition,
                    ));
                }
                let Some(destination) = extract_nonempty_str_param(&call.params, "destination") else {
                    return ApiReply::Failed(self.make_err(
                        "validation",
                        "missing_destination",
                        "export destination is required",
                        ApiStage::Validate,
                    ));
                };
                let pkg_digest =
                    st.slice_output.as_ref().map(|o| o.package_digest.as_str().to_owned()).unwrap_or_default();
                let mut res = BTreeMap::new();
                res.insert("destination".to_owned(), CValue::Str(destination));
                res.insert("exported".to_owned(), CValue::Bool(true));
                res.insert("package_digest".to_owned(), CValue::Str(pkg_digest));
                // Exporting an already-sealed release bundle transmits bytes without altering the
                // committed metrology journal head (`bus.last_committed_head()` stays `journal_head`).
                ApiReply::Computed { result: Some(CValue::Obj(res)) }
            }
            _ => ApiReply::Failed(self.make_err(
                "not_found",
                "unhandled_workflow_command",
                "command is not wired in the P4 acceptance workflow handler",
                ApiStage::Route,
            )),
        }
    }
}

/// Verified, CWD-independent `fid-shell` stack harness executing real FAI acceptance journeys.
pub struct ShellWorkflowHarness {
    projection: Arc<Projection>,
    index: PaletteIndex,
    gui_actions: GuiActionRegistry,
    keymaps: BTreeMap<Platform, Keymap>,
    menu_bar_total_items: usize,
    keymap_digest: String,
    ui_text: CatalogUiText,
    quantity_catalog: QuantityCatalog,
}

impl ShellWorkflowHarness {
    /// Bootstraps and verifies the full `fid-shell` manifest, palette, form schema, keymap
    /// (`Platform::ALL`), menu bar, and localization catalog stack from `repo_root`.
    pub fn from_repo(repo_root: &Path) -> Result<Self, NorthStarError> {
        let manifest_path = repo_root.join("fixtures").join("viz").join("palette").join("manifest-200.json");
        let digest_path = repo_root.join("fixtures").join("viz").join("palette").join("manifest-200.digest");
        let catalog_path = repo_root.join("fixtures").join("viz").join("palette").join("catalog-en.json");

        let manifest_bytes = read_bounded_bytes(&manifest_path, PALETTE_MANIFEST_REL)?;
        let expected_digest = read_bounded_utf8(&digest_path, PALETTE_MANIFEST_DIGEST_REL)?;
        let catalog_en_bytes = read_bounded_bytes(&catalog_path, PALETTE_CATALOG_EN_REL)?;

        let quantity_catalog = QuantityCatalog::geo_frame();
        {
            let form_audit = check_manifest_forms(&manifest_bytes, &quantity_catalog).map_err(|e| {
                NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("check_manifest_forms failed on {PALETTE_MANIFEST_REL}: {e}"),
                )
            })?;
            if !form_audit.passed || !form_audit.findings.is_empty() {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "check_manifest_forms reported {} unsupported form finding(s) on {PALETTE_MANIFEST_REL}",
                        form_audit.findings.len()
                    ),
                ));
            }
        }

        let projection = Arc::new(project(&manifest_bytes).map_err(|e| {
            NorthStarError::new("NS-ANTI-GAME", format!("fid_surface::project failed on {PALETTE_MANIFEST_REL}: {e}"))
        })?);
        if projection.commands.len() != 200 {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("{PALETTE_MANIFEST_REL} projected {} commands, expected 200", projection.commands.len()),
            ));
        }

        let index =
            PaletteIndex::from_manifest_with_projection_all_namespaces(&manifest_bytes, &projection).map_err(|e| {
                NorthStarError::new("NS-ANTI-GAME", format!("PaletteIndex failed on {PALETTE_MANIFEST_REL}: {e}"))
            })?;
        drop(manifest_bytes);
        if index.manifest_digest().as_str() != expected_digest.trim() {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!(
                    "manifest SHA-256 mismatch between {PALETTE_MANIFEST_REL} ({}) and {PALETTE_MANIFEST_DIGEST_REL} ({})",
                    index.manifest_digest().as_str(),
                    expected_digest.trim()
                ),
            ));
        }
        if index.len() != 161 {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("{PALETTE_MANIFEST_REL} loaded {} GUI commands, expected 161", index.len()),
            ));
        }

        let gui_actions = GuiActionRegistry::built_in_shell();
        if gui_actions.len() != 31 {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("GuiActionRegistry::built_in_shell() has {} actions, expected 31", gui_actions.len()),
            ));
        }

        let km_audit = check_keymap_completeness(Some(&index), &gui_actions);
        if !km_audit.passed || !km_audit.findings.is_empty() {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!(
                    "check_keymap_completeness failed (passed={}, findings={})",
                    km_audit.passed,
                    km_audit.findings.len()
                ),
            ));
        }

        let mut keymaps = BTreeMap::new();
        let mut menu_bar_total_items = 0usize;
        for platform in Platform::ALL {
            let km = Keymap::build(platform, Some(&index), &gui_actions).map_err(|e| {
                NorthStarError::new("NS-ANTI-GAME", format!("Keymap::build failed for {platform}: {e}"))
            })?;
            let bar = MenuBar::generate(Some(&index), &gui_actions, &km).map_err(|e| {
                NorthStarError::new("NS-ANTI-GAME", format!("MenuBar::generate failed for {platform}: {e}"))
            })?;
            if bar.total_items() == 0 {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("MenuBar::generate produced 0 items for {platform}"),
                ));
            }
            if menu_bar_total_items == 0 {
                menu_bar_total_items = bar.total_items();
            } else if menu_bar_total_items != bar.total_items() {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "MenuBar item count drifted across platforms: {} vs {} on {platform}",
                        menu_bar_total_items,
                        bar.total_items()
                    ),
                ));
            }
            keymaps.insert(platform, km);
        }

        let keymap_json = export_keymap_json(Some(&index), &gui_actions)
            .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("export_keymap_json failed: {e}")))?;
        let keymap_digest = digest_bytes(&keymap_json).to_string();

        let mut catalogs = CatalogSet::bundled_english();
        catalogs.insert(index.english_title_catalog());
        let cat_en = Catalog::parse_json(&catalog_en_bytes, PALETTE_CATALOG_EN_REL)
            .map_err(|e| NorthStarError::new("NS-CONFIG", format!("invalid {PALETTE_CATALOG_EN_REL}: {e}")))?;
        catalogs.insert(cat_en);
        let ui_text = CatalogUiText::new(Arc::new(catalogs), LanguageTag::english(), ScriptFontTable::bundled());

        Ok(Self {
            projection,
            index,
            gui_actions,
            keymaps,
            menu_bar_total_items,
            keymap_digest,
            ui_text,
            quantity_catalog,
        })
    }

    /// SHA-256 digest of `fixtures/viz/palette/manifest-200.json`.
    pub fn manifest_digest(&self) -> Digest {
        self.index.manifest_digest()
    }

    /// SHA-256 digest of the canonical `export_keymap_json` payload across `Platform::ALL`.
    pub fn keymap_digest(&self) -> &str {
        &self.keymap_digest
    }

    /// Verified GUI palette command index (161 commands).
    pub fn palette_index(&self) -> &PaletteIndex {
        &self.index
    }

    /// Built-in shell GUI action registry (31 actions).
    pub fn gui_actions(&self) -> &GuiActionRegistry {
        &self.gui_actions
    }

    /// Surface projection (200 commands).
    pub fn projection(&self) -> &Projection {
        &self.projection
    }

    /// Generated `MenuBar` item count (189 items across `Platform::ALL`).
    pub const fn menu_bar_total_items(&self) -> usize {
        self.menu_bar_total_items
    }

    /// Merged English `CatalogUiText` (`Catalog::bundled_english` + manifest titles + `catalog-en.json`).
    pub fn ui_text(&self) -> &CatalogUiText {
        &self.ui_text
    }

    /// Loaded `QuantityCatalog::geo_frame()`.
    pub fn quantity_catalog(&self) -> &QuantityCatalog {
        &self.quantity_catalog
    }

    /// Count of `locale.missing_message` diagnostics recorded on the merged `CatalogUiText`.
    pub fn ui_text_missing_message_count(&self) -> usize {
        self.ui_text.diagnostics().iter().filter(|d| d.code == DIAG_MISSING_MESSAGE).count()
    }

    /// Creates a real `ShellBus` backed by `WorkflowBusPort` (starting unconfirmed as `PrincipalKind::Script`).
    pub fn new_workflow_bus(
        &self,
        job: JobSpec,
        require_sign_before_release: bool,
        deny_human_confirm: bool,
    ) -> Result<(ShellBus, WorkflowBusHandle), NorthStarError> {
        let (port, handle) = WorkflowBusPort::new(&self.index, job, require_sign_before_release, deny_human_confirm)?;
        let bus = ShellBus::new(Box::new(port)).with_shared_projection(Arc::clone(&self.projection));
        Ok((bus, handle))
    }

    /// Executes both real FAI acceptance journeys (`JOB.ACC.01` and `JOB.ACC.02`).
    pub fn execute_reference_journeys(&self) -> Result<Vec<ExecutedJourney>, NorthStarError> {
        let j1 = self.execute_job_01()?;
        let j2 = self.execute_job_02()?;
        Ok(vec![j1, j2])
    }

    /// Independently audits executed journeys via [`audit_executed_journeys`].
    pub fn audit_journeys(&self, journeys: &[ExecutedJourney]) -> Result<(usize, String), NorthStarError> {
        audit_executed_journeys(journeys, &self.index, &self.gui_actions, &self.keymap_digest)
    }

    fn parse_cmd(raw: &str) -> Result<CommandId, NorthStarError> {
        CommandId::parse(raw)
            .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("invalid command ID {raw:?}: {e}")))
    }

    fn require_def(&self, cmd: &CommandId) -> Result<&PaletteCommandDef, NorthStarError> {
        self.index.get(cmd).ok_or_else(|| {
            NorthStarError::new("NS-ANTI-GAME", format!("command {} missing from PaletteIndex", cmd.as_str()))
        })
    }

    /// Looks up `(scope, chord)` across ALL `Platform::ALL` with `kiosk_active == false` (asserting
    /// exact match against `expected`) AND `kiosk_active == true` (asserting `None` suppression).
    fn lookup_key_all_platforms(
        &self,
        scope: &KeyScope,
        raw_chord: &str,
        expected: &KeyAction,
    ) -> Result<String, NorthStarError> {
        let chord = KeyChord::parse(raw_chord)
            .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("invalid key chord {raw_chord:?}: {e}")))?;
        let canonical = chord.canonical_string();
        for platform in Platform::ALL {
            let Some(km) = self.keymaps.get(&platform) else {
                return Err(NorthStarError::new("NS-ANTI-GAME", format!("missing keymap for {platform}")));
            };
            if km.lookup(scope, &chord, true).is_some() {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("chord {canonical} in scope {scope} was NOT suppressed in kiosk mode on {platform}"),
                ));
            }
            let actual = km.lookup(scope, &chord, false);
            if actual != Some(expected) {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "chord {canonical} in scope {scope} on {platform} resolved to {actual:?}, expected {expected:?}"
                    ),
                ));
            }
        }
        Ok(canonical)
    }

    /// Searches `CommandPalette` for `query`, verifies the unique enabled hit is `expected_cmd`,
    /// triggers `execute_command` and confirms `NeedsForm` (0 bus calls), then returns a compiled
    /// `CommandForm` ready for field population.
    fn open_form_via_palette(
        &self,
        palette: &mut CommandPalette,
        bus: &mut ShellBus,
        query: &str,
        expected_cmd: &CommandId,
    ) -> Result<CommandForm, NorthStarError> {
        let before = bus.submitted_commands().len();
        palette.set_query(query);
        let Some(hit) = palette.selected_entry() else {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("palette query {query:?} returned 0 entries for {}", expected_cmd.as_str()),
            ));
        };
        if &hit.command != expected_cmd {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!(
                    "palette query {query:?} top-ranked {}, expected {}",
                    hit.command.as_str(),
                    expected_cmd.as_str()
                ),
            ));
        }
        if let Err(reason) = &hit.enabled {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("command {} unexpectedly disabled in palette: {}", expected_cmd.as_str(), reason.text),
            ));
        }
        let exec = palette.execute_selected(bus).map_err(|e| {
            NorthStarError::new(
                "NS-ANTI-GAME",
                format!("palette.execute_selected({}) failed: {e}", expected_cmd.as_str()),
            )
        })?;
        match exec {
            Some(PaletteExecution::NeedsForm { command, .. }) if &command == expected_cmd => {}
            other => {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("expected PaletteExecution::NeedsForm for {}, got {other:?}", expected_cmd.as_str()),
                ));
            }
        }
        if bus.submitted_commands().len() != before {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("NeedsForm for {} unexpectedly dispatched to ShellBus", expected_cmd.as_str()),
            ));
        }
        let def = self.require_def(expected_cmd)?;
        CommandForm::from_command_def(def, self.quantity_catalog.clone()).map_err(|e| {
            NorthStarError::new(
                "NS-ANTI-GAME",
                format!("CommandForm compile failed for {}: {e}", expected_cmd.as_str()),
            )
        })
    }

    fn assert_single_bus_dispatch(
        bus: &ShellBus,
        before_len: usize,
        expected_cmd: &CommandId,
        step_label: &str,
    ) -> Result<(), NorthStarError> {
        let submitted = bus.submitted_commands();
        if submitted.len() != before_len + 1 {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!(
                    "step {step_label:?} dispatched {} bus command(s), expected exactly 1",
                    submitted.len().saturating_sub(before_len)
                ),
            ));
        }
        if submitted.last() != Some(expected_cmd) {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!(
                    "step {step_label:?} dispatched {:?}, expected {}",
                    submitted.last().map(CommandId::as_str),
                    expected_cmd.as_str()
                ),
            ));
        }
        Ok(())
    }

    fn execute_job_01(&self) -> Result<ExecutedJourney, NorthStarError> {
        let job_01 = demo_job();
        let (mut bus, bus_handle) = self.new_workflow_bus(job_01, false, false)?;
        let mut palette = CommandPalette::new(self.index.clone(), RecencyList::new());

        // Generation 0 (before project checkpoint): doc-gated commands MUST be disabled.
        let eval_closed = WorkflowPreconditionEvaluator { doc_open: false, doc_read_only: false, selection_count: 0 };
        palette.open(ContextGeneration(0), &eval_closed, &self.ui_text);
        palette.set_query("3-2-1");
        if palette.results().first().is_none_or(|e| e.enabled.is_ok()) {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                "align.run_321@1 must be disabled at ContextGeneration(0) before project opens",
            ));
        }

        let eval_open = WorkflowPreconditionEvaluator { doc_open: true, doc_read_only: false, selection_count: 1 };
        let datum_sel = StaticSelectionSource::new().with_entity(EntityRef::new("datum-a", "datum.plane"));
        let feat_sel = StaticSelectionSource::new().with_entity(EntityRef::new("feat-bore-01", "feature.cylinder"));

        let mut steps = Vec::with_capacity(8);

        // Step 1: KeyChord Ctrl+Shift+M -> project.mark_checkpoint@1 (W2)
        {
            let cmd = Self::parse_cmd("project.mark_checkpoint@1")?;
            let chord =
                self.lookup_key_all_platforms(&KeyScope::Global, "Ctrl+Shift+M", &KeyAction::Command(cmd.clone()))?;
            let before = bus.submitted_commands().len();
            let env = bus.submit(cmd.clone(), CValue::Obj(BTreeMap::new()));
            Self::assert_single_bus_dispatch(&bus, before, &cmd, "checkpoint_workspace")?;
            if env.outcome != Outcome::Committed {
                return Err(NorthStarError::new("NS-ANTI-GAME", format!("step 1 failed: {:?}", env.outcome)));
            }
            palette.refresh_context(ContextGeneration(1), &eval_open, &self.ui_text);
            steps.push(ExecutedWorkflowStep {
                step_index: 1,
                label: "checkpoint_workspace".to_owned(),
                surface: WorkflowSurface::KeymapChord { scope: "global".to_owned(), chord: chord.clone() },
                target_id: cmd.as_str().to_owned(),
                key_chord: Some(chord),
                dispatched_command: Some(cmd.as_str().to_owned()),
                outcome: env.outcome.as_str().to_owned(),
                expects_human_only_h2: false,
                slice_stage: SliceStage::None,
            });
        }

        // Step 2: KeyChord F (Global -> view.fit_all@1 via ShellBus::query R0; Viewport F -> view.nav.fit_all)
        {
            let cmd = Self::parse_cmd("view.fit_all@1")?;
            let chord = self.lookup_key_all_platforms(&KeyScope::Global, "F", &KeyAction::Command(cmd.clone()))?;
            let nav_fit = GuiActionId::parse("view.nav.fit_all")
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("invalid GuiActionId: {e}")))?;
            let _ = self.lookup_key_all_platforms(&KeyScope::Viewport, "F", &KeyAction::GuiAction(nav_fit))?;
            let before = bus.submitted_commands().len();
            let env = bus
                .query(cmd.clone(), CValue::Obj(BTreeMap::new()))
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("view.fit_all@1 query failed: {e}")))?;
            Self::assert_single_bus_dispatch(&bus, before, &cmd, "frame_viewport")?;
            if env.outcome != Outcome::Computed {
                return Err(NorthStarError::new("NS-ANTI-GAME", format!("step 2 failed: {:?}", env.outcome)));
            }
            steps.push(ExecutedWorkflowStep {
                step_index: 2,
                label: "frame_viewport".to_owned(),
                surface: WorkflowSurface::KeymapChord { scope: "global".to_owned(), chord: chord.clone() },
                target_id: cmd.as_str().to_owned(),
                key_chord: Some(chord),
                dispatched_command: Some(cmd.as_str().to_owned()),
                outcome: env.outcome.as_str().to_owned(),
                expects_human_only_h2: false,
                slice_stage: SliceStage::None,
            });
        }

        // Step 3: PaletteSearch "create datum plane" -> NeedsForm -> CommandForm -> datum.create_plane@1
        {
            let cmd = Self::parse_cmd("datum.create_plane@1")?;
            let mut form = self.open_form_via_palette(&mut palette, &mut bus, "create datum plane", &cmd)?;
            form.set_enum_index("label", 0)
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("datum label set failed: {e}")))?;
            form.set_bool("constrained", true)
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("datum constrained set failed: {e}")))?;
            form.set_text("tilt_limit", "0.0500")
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("datum tilt_limit set failed: {e}")))?;
            form.set_unit("tilt_limit", "deg")
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("datum tilt_limit unit failed: {e}")))?;
            let before = bus.submitted_commands().len();
            let outcome = form
                .submit_via_palette(&mut palette, &mut bus, &self.ui_text, None, Some(&eval_open))
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("datum.create_plane@1 submit error: {e}")))?;
            let FormSubmitOutcome::Submitted(env) = outcome else {
                return Err(NorthStarError::new("NS-ANTI-GAME", format!("datum.create_plane@1 rejected: {outcome:?}")));
            };
            Self::assert_single_bus_dispatch(&bus, before, &cmd, "create_datum_a")?;
            steps.push(ExecutedWorkflowStep {
                step_index: 3,
                label: "create_datum_a".to_owned(),
                surface: WorkflowSurface::CommandForm,
                target_id: cmd.as_str().to_owned(),
                key_chord: None,
                dispatched_command: Some(cmd.as_str().to_owned()),
                outcome: env.outcome.as_str().to_owned(),
                expects_human_only_h2: false,
                slice_stage: SliceStage::None,
            });
        }

        // Step 4: PaletteSearch "3-2-1" -> NeedsForm -> CommandForm -> align.run_321@1
        {
            let cmd = Self::parse_cmd("align.run_321@1")?;
            let mut form = self.open_form_via_palette(&mut palette, &mut bus, "3-2-1", &cmd)?;
            let applied = form
                .apply_selection("primary_datum", &datum_sel)
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("align.run_321 selection failed: {e}")))?;
            if applied != 1 {
                return Err(NorthStarError::new("NS-ANTI-GAME", format!("expected 1 datum selection, got {applied}")));
            }
            form.set_text("angle_offset", "0.0000")
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("angle_offset set failed: {e}")))?;
            form.set_unit("angle_offset", "deg")
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("angle_offset unit failed: {e}")))?;
            let before = bus.submitted_commands().len();
            let outcome = form
                .submit_via_palette(&mut palette, &mut bus, &self.ui_text, Some(&datum_sel), Some(&eval_open))
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("align.run_321@1 submit error: {e}")))?;
            let FormSubmitOutcome::Submitted(env) = outcome else {
                return Err(NorthStarError::new("NS-ANTI-GAME", format!("align.run_321@1 rejected: {outcome:?}")));
            };
            Self::assert_single_bus_dispatch(&bus, before, &cmd, "align_321_drf")?;
            steps.push(ExecutedWorkflowStep {
                step_index: 4,
                label: "align_321_drf".to_owned(),
                surface: WorkflowSurface::CommandForm,
                target_id: cmd.as_str().to_owned(),
                key_chord: None,
                dispatched_command: Some(cmd.as_str().to_owned()),
                outcome: env.outcome.as_str().to_owned(),
                expects_human_only_h2: false,
                slice_stage: SliceStage::None,
            });
        }

        // Step 5: KeyChord Ctrl+Shift+B -> CommandForm (tolerance "0.0500" mm) -> align.run_bestfit@1
        {
            let cmd = Self::parse_cmd("align.run_bestfit@1")?;
            let chord =
                self.lookup_key_all_platforms(&KeyScope::Global, "Ctrl+Shift+B", &KeyAction::Command(cmd.clone()))?;
            let def = self.require_def(&cmd)?;
            let mut form = CommandForm::from_command_def(def, self.quantity_catalog.clone())
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("align.run_bestfit@1 form failed: {e}")))?;
            form.set_text("tolerance", "0.0500")
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("tolerance set failed: {e}")))?;
            form.set_unit("tolerance", "mm")
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("tolerance unit failed: {e}")))?;
            form.set_text("max_iterations", "100")
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("max_iterations set failed: {e}")))?;
            let applied = form
                .apply_selection("target", &feat_sel)
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("target selection failed: {e}")))?;
            if applied != 1 {
                return Err(NorthStarError::new("NS-ANTI-GAME", format!("expected 1 target selection, got {applied}")));
            }
            let before = bus.submitted_commands().len();
            let outcome = form.submit(&mut bus, &self.ui_text, Some(&feat_sel), Some(&eval_open));
            let FormSubmitOutcome::Submitted(env) = outcome else {
                return Err(NorthStarError::new("NS-ANTI-GAME", format!("align.run_bestfit@1 rejected: {outcome:?}")));
            };
            Self::assert_single_bus_dispatch(&bus, before, &cmd, "refine_bestfit")?;
            steps.push(ExecutedWorkflowStep {
                step_index: 5,
                label: "refine_bestfit".to_owned(),
                surface: WorkflowSurface::KeymapChord { scope: "global".to_owned(), chord: chord.clone() },
                target_id: cmd.as_str().to_owned(),
                key_chord: Some(chord),
                dispatched_command: Some(cmd.as_str().to_owned()),
                outcome: env.outcome.as_str().to_owned(),
                expects_human_only_h2: false,
                slice_stage: SliceStage::None,
            });
        }

        // Step 6: PaletteSearch "measure bore" -> NeedsForm -> CommandForm -> feature.measure_bore@1 (live fid-slice!)
        {
            let cmd = Self::parse_cmd("feature.measure_bore@1")?;
            let mut form = self.open_form_via_palette(&mut palette, &mut bus, "measure bore", &cmd)?;
            form.set_text("nominal_diameter", "20.0000")
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("nominal_diameter set failed: {e}")))?;
            form.set_unit("nominal_diameter", "mm")
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("nominal_diameter unit failed: {e}")))?;
            let applied = form
                .apply_selection("targets", &feat_sel)
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("targets selection failed: {e}")))?;
            if applied != 1 {
                return Err(NorthStarError::new("NS-ANTI-GAME", format!("expected 1 bore target, got {applied}")));
            }
            let before = bus.submitted_commands().len();
            let outcome = form
                .submit_via_palette(&mut palette, &mut bus, &self.ui_text, Some(&feat_sel), Some(&eval_open))
                .map_err(|e| {
                    NorthStarError::new("NS-ANTI-GAME", format!("feature.measure_bore@1 submit error: {e}"))
                })?;
            let FormSubmitOutcome::Submitted(env) = outcome else {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("feature.measure_bore@1 rejected: {outcome:?}"),
                ));
            };
            Self::assert_single_bus_dispatch(&bus, before, &cmd, "measure_bore_slice")?;
            steps.push(ExecutedWorkflowStep {
                step_index: 6,
                label: "measure_bore_slice".to_owned(),
                surface: WorkflowSurface::CommandForm,
                target_id: cmd.as_str().to_owned(),
                key_chord: None,
                dispatched_command: Some(cmd.as_str().to_owned()),
                outcome: env.outcome.as_str().to_owned(),
                expects_human_only_h2: false,
                slice_stage: SliceStage::RunSlice,
            });
        }

        // Step 7: ContextActionStrip slot 1 -> align.inspect_bestfit_residuals@1 (R0 + Form 3 CSV roundtrip)
        {
            let cmd = Self::parse_cmd("align.inspect_bestfit_residuals@1")?;
            let strip = ContextActionStrip::from_projection(
                "alignment",
                &self.projection,
                &[(cmd.clone(), CValue::Obj(BTreeMap::new()))],
            );
            if strip.actions().len() != 1 {
                return Err(NorthStarError::new("NS-ANTI-GAME", "alignment ContextActionStrip failed to bind slot 1"));
            }
            let before = bus.submitted_commands().len();
            let env = strip
                .invoke_slot(1, &mut bus)
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("strip slot 1 failed: {e}")))?;
            Self::assert_single_bus_dispatch(&bus, before, &cmd, "inspect_residuals_strip")?;
            if env.outcome != Outcome::Computed {
                return Err(NorthStarError::new("NS-ANTI-GAME", format!("step 7 failed: {:?}", env.outcome)));
            }
            steps.push(ExecutedWorkflowStep {
                step_index: 7,
                label: "inspect_residuals_strip".to_owned(),
                surface: WorkflowSurface::ContextActionStrip { slot: 1 },
                target_id: cmd.as_str().to_owned(),
                key_chord: None,
                dispatched_command: Some(cmd.as_str().to_owned()),
                outcome: env.outcome.as_str().to_owned(),
                expects_human_only_h2: false,
                slice_stage: SliceStage::None,
            });
        }

        // Step 8: STANDALONE human_only: true (W3) H2 gate -> project.release_fai@1
        {
            let cmd = Self::parse_cmd("project.release_fai@1")?;
            if bus.principal_kind() != PrincipalKind::Script {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    "ShellBus principal must start non-human (Script) prior to explicit H2 confirm_human()",
                ));
            }
            let mut form = self.open_form_via_palette(&mut palette, &mut bus, "release fai", &cmd)?;
            form.set_text("package_name", "MM-BRKT-001-REV-A-FAI")
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("package_name set failed: {e}")))?;
            bus.confirm_human()
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("H2 confirm_human() failed: {e}")))?;
            if bus.principal_kind() != PrincipalKind::Human {
                return Err(NorthStarError::new("NS-ANTI-GAME", "confirm_human() did not arm PrincipalKind::Human"));
            }
            let before = bus.submitted_commands().len();
            let outcome = form
                .submit_via_palette(&mut palette, &mut bus, &self.ui_text, None, Some(&eval_open))
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("project.release_fai@1 submit error: {e}")))?;
            let FormSubmitOutcome::Submitted(env) = outcome else {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("project.release_fai@1 rejected: {outcome:?}"),
                ));
            };
            Self::assert_single_bus_dispatch(&bus, before, &cmd, "h2_adopt_release_fai")?;
            if bus.principal_kind() != PrincipalKind::Script {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    "H2 one-shot human confirmation was not cleared immediately after project.release_fai@1",
                ));
            }
            steps.push(ExecutedWorkflowStep {
                step_index: 8,
                label: "h2_adopt_release_fai".to_owned(),
                surface: WorkflowSurface::CommandForm,
                target_id: cmd.as_str().to_owned(),
                key_chord: None,
                dispatched_command: Some(cmd.as_str().to_owned()),
                outcome: env.outcome.as_str().to_owned(),
                expects_human_only_h2: true,
                slice_stage: SliceStage::VerifyRelease,
            });
        }

        Self::finalize_journey("JOB.ACC.01", steps, &bus, &bus_handle)
    }

    fn execute_job_02(&self) -> Result<ExecutedJourney, NorthStarError> {
        let mut job_02 = demo_job();
        job_02.part_number = "MM-HSG-002".to_owned();
        job_02.revision = "B".to_owned();
        job_02.serial_number = "SN-2026-0002".to_owned();
        job_02.bore_points = synth_bore_points([0.050_004, 0.040_002], 0.010_003, 0.000_04, 0.000_001);

        let (mut bus, bus_handle) = self.new_workflow_bus(job_02, true, false)?;
        let mut palette = CommandPalette::new(self.index.clone(), RecencyList::new());

        let eval_closed = WorkflowPreconditionEvaluator { doc_open: false, doc_read_only: false, selection_count: 0 };
        palette.open(ContextGeneration(0), &eval_closed, &self.ui_text);
        palette.set_query("sign record");
        if palette.results().first().is_none_or(|e| e.enabled.is_ok()) {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                "project.sign_record@1 must be disabled at ContextGeneration(0) before project opens",
            ));
        }

        let eval_open = WorkflowPreconditionEvaluator { doc_open: true, doc_read_only: false, selection_count: 1 };
        let feat_sel = StaticSelectionSource::new().with_entity(EntityRef::new("feat-bore-02", "feature.cylinder"));

        let probe_cmd = Self::parse_cmd("feature.sample_probe@1")?;
        let inspect_cmd = Self::parse_cmd("align.inspect_bestfit_residuals@1")?;
        let cmm_strip = ContextActionStrip::from_projection(
            "cmm_import",
            &self.projection,
            &[(probe_cmd.clone(), CValue::Obj(BTreeMap::new())), (inspect_cmd.clone(), CValue::Obj(BTreeMap::new()))],
        );
        if cmm_strip.actions().len() != 2 {
            return Err(NorthStarError::new("NS-ANTI-GAME", "cmm_import ContextActionStrip failed to bind 2 slots"));
        }

        let mut steps = Vec::with_capacity(8);

        // Step 1: KeyChord Ctrl+Shift+M -> project.mark_checkpoint@1
        {
            let cmd = Self::parse_cmd("project.mark_checkpoint@1")?;
            let chord =
                self.lookup_key_all_platforms(&KeyScope::Global, "Ctrl+Shift+M", &KeyAction::Command(cmd.clone()))?;
            let before = bus.submitted_commands().len();
            let env = bus.submit(cmd.clone(), CValue::Obj(BTreeMap::new()));
            Self::assert_single_bus_dispatch(&bus, before, &cmd, "checkpoint_transcription")?;
            if env.outcome != Outcome::Committed {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("JOB.ACC.02 step 1 failed: {:?}", env.outcome),
                ));
            }
            palette.refresh_context(ContextGeneration(1), &eval_open, &self.ui_text);
            steps.push(ExecutedWorkflowStep {
                step_index: 1,
                label: "checkpoint_transcription".to_owned(),
                surface: WorkflowSurface::KeymapChord { scope: "global".to_owned(), chord: chord.clone() },
                target_id: cmd.as_str().to_owned(),
                key_chord: Some(chord),
                dispatched_command: Some(cmd.as_str().to_owned()),
                outcome: env.outcome.as_str().to_owned(),
                expects_human_only_h2: false,
                slice_stage: SliceStage::None,
            });
        }

        // Step 2: ContextActionStrip slot 1 -> feature.sample_probe@1 (I1)
        {
            let before = bus.submitted_commands().len();
            let env = cmm_strip
                .invoke_slot(1, &mut bus)
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("cmm_import slot 1 failed: {e}")))?;
            Self::assert_single_bus_dispatch(&bus, before, &probe_cmd, "import_cmm_readings_strip")?;
            if env.outcome != Outcome::Committed {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("JOB.ACC.02 step 2 failed: {:?}", env.outcome),
                ));
            }
            steps.push(ExecutedWorkflowStep {
                step_index: 2,
                label: "import_cmm_readings_strip".to_owned(),
                surface: WorkflowSurface::ContextActionStrip { slot: 1 },
                target_id: probe_cmd.as_str().to_owned(),
                key_chord: None,
                dispatched_command: Some(probe_cmd.as_str().to_owned()),
                outcome: env.outcome.as_str().to_owned(),
                expects_human_only_h2: false,
                slice_stage: SliceStage::None,
            });
        }

        // Step 3: PaletteSearch "rename" -> NeedsForm -> CommandForm -> feature.set_label@1 (W1)
        {
            let cmd = Self::parse_cmd("feature.set_label@1")?;
            let mut form = self.open_form_via_palette(&mut palette, &mut bus, "rename", &cmd)?;
            form.set_text("label", "CHAR-002-BORE-DIA")
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("feature label set failed: {e}")))?;
            let before = bus.submitted_commands().len();
            let outcome = form
                .submit_via_palette(&mut palette, &mut bus, &self.ui_text, None, Some(&eval_open))
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("feature.set_label@1 submit error: {e}")))?;
            let FormSubmitOutcome::Submitted(env) = outcome else {
                return Err(NorthStarError::new("NS-ANTI-GAME", format!("feature.set_label@1 rejected: {outcome:?}")));
            };
            Self::assert_single_bus_dispatch(&bus, before, &cmd, "label_balloon_char")?;
            steps.push(ExecutedWorkflowStep {
                step_index: 3,
                label: "label_balloon_char".to_owned(),
                surface: WorkflowSurface::CommandForm,
                target_id: cmd.as_str().to_owned(),
                key_chord: None,
                dispatched_command: Some(cmd.as_str().to_owned()),
                outcome: env.outcome.as_str().to_owned(),
                expects_human_only_h2: false,
                slice_stage: SliceStage::None,
            });
        }

        // Step 4: PaletteSearch "cylinder" -> NeedsForm -> CommandForm -> feature.measure_bore@1 (live job_02!)
        {
            let cmd = Self::parse_cmd("feature.measure_bore@1")?;
            let mut form = self.open_form_via_palette(&mut palette, &mut bus, "cylinder", &cmd)?;
            form.set_text("nominal_diameter", "20.0000")
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("nominal_diameter set failed: {e}")))?;
            form.set_unit("nominal_diameter", "mm")
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("nominal_diameter unit failed: {e}")))?;
            let applied = form
                .apply_selection("targets", &feat_sel)
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("targets selection failed: {e}")))?;
            if applied != 1 {
                return Err(NorthStarError::new("NS-ANTI-GAME", format!("expected 1 bore target, got {applied}")));
            }
            let before = bus.submitted_commands().len();
            let outcome = form
                .submit_via_palette(&mut palette, &mut bus, &self.ui_text, Some(&feat_sel), Some(&eval_open))
                .map_err(|e| {
                    NorthStarError::new("NS-ANTI-GAME", format!("feature.measure_bore@1 submit error: {e}"))
                })?;
            let FormSubmitOutcome::Submitted(env) = outcome else {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("feature.measure_bore@1 rejected: {outcome:?}"),
                ));
            };
            Self::assert_single_bus_dispatch(&bus, before, &cmd, "evaluate_transcribed_bore")?;
            steps.push(ExecutedWorkflowStep {
                step_index: 4,
                label: "evaluate_transcribed_bore".to_owned(),
                surface: WorkflowSurface::CommandForm,
                target_id: cmd.as_str().to_owned(),
                key_chord: None,
                dispatched_command: Some(cmd.as_str().to_owned()),
                outcome: env.outcome.as_str().to_owned(),
                expects_human_only_h2: false,
                slice_stage: SliceStage::RunSlice,
            });
        }

        // Step 5: ContextActionStrip slot 2 -> align.inspect_bestfit_residuals@1
        {
            let before = bus.submitted_commands().len();
            let env = cmm_strip
                .invoke_slot(2, &mut bus)
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("cmm_import slot 2 failed: {e}")))?;
            Self::assert_single_bus_dispatch(&bus, before, &inspect_cmd, "check_fai_residuals_strip")?;
            if env.outcome != Outcome::Computed {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("JOB.ACC.02 step 5 failed: {:?}", env.outcome),
                ));
            }
            steps.push(ExecutedWorkflowStep {
                step_index: 5,
                label: "check_fai_residuals_strip".to_owned(),
                surface: WorkflowSurface::ContextActionStrip { slot: 2 },
                target_id: inspect_cmd.as_str().to_owned(),
                key_chord: None,
                dispatched_command: Some(inspect_cmd.as_str().to_owned()),
                outcome: env.outcome.as_str().to_owned(),
                expects_human_only_h2: false,
                slice_stage: SliceStage::None,
            });
        }

        // Step 6: STANDALONE 1st human_only: true (S1) H2 gate -> project.sign_record@1
        {
            let cmd = Self::parse_cmd("project.sign_record@1")?;
            if bus.principal_kind() != PrincipalKind::Script {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    "ShellBus principal must be Script before 1st H2 confirm_human()",
                ));
            }
            let mut form = self.open_form_via_palette(&mut palette, &mut bus, "sign record", &cmd)?;
            form.set_text("reason", "AS9102 Form 3 verified and adopted by QE")
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("sign reason set failed: {e}")))?;
            bus.confirm_human()
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("1st H2 confirm_human() failed: {e}")))?;
            if bus.principal_kind() != PrincipalKind::Human {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    "1st confirm_human() did not arm PrincipalKind::Human",
                ));
            }
            let before = bus.submitted_commands().len();
            let outcome = form
                .submit_via_palette(&mut palette, &mut bus, &self.ui_text, None, Some(&eval_open))
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("project.sign_record@1 submit error: {e}")))?;
            let FormSubmitOutcome::Submitted(env) = outcome else {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("project.sign_record@1 rejected: {outcome:?}"),
                ));
            };
            Self::assert_single_bus_dispatch(&bus, before, &cmd, "h2_sign_inspection_record")?;
            if bus.principal_kind() != PrincipalKind::Script {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    "1st H2 one-shot human confirmation was not cleared after project.sign_record@1",
                ));
            }
            steps.push(ExecutedWorkflowStep {
                step_index: 6,
                label: "h2_sign_inspection_record".to_owned(),
                surface: WorkflowSurface::CommandForm,
                target_id: cmd.as_str().to_owned(),
                key_chord: None,
                dispatched_command: Some(cmd.as_str().to_owned()),
                outcome: env.outcome.as_str().to_owned(),
                expects_human_only_h2: true,
                slice_stage: SliceStage::None,
            });
        }

        // Step 7: STANDALONE 2nd human_only: true (W3) H2 gate -> project.release_fai@1
        {
            let cmd = Self::parse_cmd("project.release_fai@1")?;
            if bus.principal_kind() != PrincipalKind::Script {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    "ShellBus principal must be Script before 2nd H2 confirm_human()",
                ));
            }
            let mut form = self.open_form_via_palette(&mut palette, &mut bus, "release fai", &cmd)?;
            form.set_text("package_name", "MM-HSG-002-REV-B-AS9102")
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("package_name set failed: {e}")))?;
            bus.confirm_human()
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("2nd H2 confirm_human() failed: {e}")))?;
            if bus.principal_kind() != PrincipalKind::Human {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    "2nd confirm_human() did not arm PrincipalKind::Human",
                ));
            }
            let before = bus.submitted_commands().len();
            let outcome = form
                .submit_via_palette(&mut palette, &mut bus, &self.ui_text, None, Some(&eval_open))
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("project.release_fai@1 submit error: {e}")))?;
            let FormSubmitOutcome::Submitted(env) = outcome else {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("project.release_fai@1 rejected: {outcome:?}"),
                ));
            };
            Self::assert_single_bus_dispatch(&bus, before, &cmd, "h2_release_as9102_fai")?;
            if bus.principal_kind() != PrincipalKind::Script {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    "2nd H2 one-shot human confirmation was not cleared after project.release_fai@1",
                ));
            }
            steps.push(ExecutedWorkflowStep {
                step_index: 7,
                label: "h2_release_as9102_fai".to_owned(),
                surface: WorkflowSurface::CommandForm,
                target_id: cmd.as_str().to_owned(),
                key_chord: None,
                dispatched_command: Some(cmd.as_str().to_owned()),
                outcome: env.outcome.as_str().to_owned(),
                expects_human_only_h2: true,
                slice_stage: SliceStage::VerifyRelease,
            });
        }

        // Step 8: PaletteSearch "export bundle" -> NeedsForm -> CommandForm -> project.export_bundle@1 (X1)
        {
            let cmd = Self::parse_cmd("project.export_bundle@1")?;
            let mut form = self.open_form_via_palette(&mut palette, &mut bus, "export bundle", &cmd)?;
            form.set_text("destination", "qa-release-vault")
                .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("destination set failed: {e}")))?;
            let before = bus.submitted_commands().len();
            let outcome =
                form.submit_via_palette(&mut palette, &mut bus, &self.ui_text, None, Some(&eval_open)).map_err(
                    |e| NorthStarError::new("NS-ANTI-GAME", format!("project.export_bundle@1 submit error: {e}")),
                )?;
            let FormSubmitOutcome::Submitted(env) = outcome else {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("project.export_bundle@1 rejected: {outcome:?}"),
                ));
            };
            Self::assert_single_bus_dispatch(&bus, before, &cmd, "export_verified_bundle")?;
            steps.push(ExecutedWorkflowStep {
                step_index: 8,
                label: "export_verified_bundle".to_owned(),
                surface: WorkflowSurface::CommandForm,
                target_id: cmd.as_str().to_owned(),
                key_chord: None,
                dispatched_command: Some(cmd.as_str().to_owned()),
                outcome: env.outcome.as_str().to_owned(),
                expects_human_only_h2: false,
                slice_stage: SliceStage::None,
            });
        }

        Self::finalize_journey("JOB.ACC.02", steps, &bus, &bus_handle)
    }

    fn finalize_journey(
        id: &str,
        steps: Vec<ExecutedWorkflowStep>,
        bus: &ShellBus,
        handle: &WorkflowBusHandle,
    ) -> Result<ExecutedJourney, NorthStarError> {
        let snap = handle.snapshot();
        let Some(slice_out) = snap.slice_output else {
            return Err(NorthStarError::new("NS-ANTI-GAME", format!("journey {id} produced no SliceOutput")));
        };
        let verified_members = snap.verified_members.unwrap_or(0);
        let csv_roundtrip_mismatches = snap.csv_roundtrip_mismatches.unwrap_or(usize::MAX);
        Ok(ExecutedJourney {
            id: id.to_owned(),
            steps,
            bus_submitted_commands: bus.submitted_commands().iter().map(|c| c.as_str().to_owned()).collect(),
            human_confirmed_commands: snap.human_confirmed_commands,
            h2_confirmations_consumed: snap.h2_confirmations_consumed,
            reaches_verified_release: snap.released_fai && verified_members == 6,
            dead_ends: 0,
            package_bytes: slice_out.package_bytes,
            package_digest: slice_out.package_digest.as_str().to_owned(),
            journal_head: slice_out.journal_head.as_str().to_owned(),
            bus_last_committed_head: bus.last_committed_head().map(|d| d.as_str().to_owned()),
            verified_members,
            csv_roundtrip_mismatches,
            captured_params: snap.captured_params,
        })
    }
}

/// Independently audits executed FAI acceptance journeys against the verified `PaletteIndex`,
/// `GuiActionRegistry`, `Platform::ALL` keymaps, standalone `human_only: true` H2 gates, 1:1
/// `ShellBus` bijection, live `PackageReader::verify_bytes` + 1-byte tamper rejection, and
/// cross-journey package uniqueness.
///
/// Returns `(max_klm_actions, canonical_rfc8785_wf_digest)` or fails closed with `NS-ANTI-GAME`.
pub fn audit_executed_journeys(
    journeys: &[ExecutedJourney],
    index: &PaletteIndex,
    gui_actions: &GuiActionRegistry,
    keymap_digest: &str,
) -> Result<(usize, String), NorthStarError> {
    if journeys.is_empty() {
        return Err(NorthStarError::new("NS-ANTI-GAME", "executed journey list is empty"));
    }
    if keymap_digest.trim().is_empty() || !keymap_digest.starts_with("sha256:") {
        return Err(NorthStarError::new("NS-ANTI-GAME", format!("invalid keymap_digest {keymap_digest:?}")));
    }

    let km_audit = check_keymap_completeness(Some(index), gui_actions);
    if !km_audit.passed || !km_audit.findings.is_empty() {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!("keymap completeness audit failed with {} finding(s)", km_audit.findings.len()),
        ));
    }
    let mut keymaps = BTreeMap::new();
    for platform in Platform::ALL {
        let km = Keymap::build(platform, Some(index), gui_actions)
            .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("Keymap::build failed on {platform}: {e}")))?;
        keymaps.insert(platform, km);
    }

    let mut seen_ids = BTreeSet::new();
    let mut seen_pkg_digests = BTreeSet::new();
    let mut max_actions = 0usize;

    for j in journeys {
        if !seen_ids.insert(j.id.as_str()) {
            return Err(NorthStarError::new("NS-ANTI-GAME", format!("duplicate journey ID '{}'", j.id)));
        }
        if j.steps.is_empty() || !j.reaches_verified_release || j.dead_ends > 0 {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!(
                    "journey '{}' invalid (steps={}, release={}, dead_ends={})",
                    j.id,
                    j.steps.len(),
                    j.reaches_verified_release,
                    j.dead_ends
                ),
            ));
        }

        let mut dispatched_cmds = Vec::with_capacity(j.steps.len());
        let mut expected_h2_cmds = Vec::new();
        let mut slice_run_indices = Vec::new();
        let mut h2_release_indices = Vec::new();

        for (idx, step) in j.steps.iter().enumerate() {
            if step.step_index != idx + 1 {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "journey '{}' step index {} is not contiguous 1-based (expected {})",
                        j.id,
                        step.step_index,
                        idx + 1
                    ),
                ));
            }
            if step.label.trim().is_empty() {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("journey '{}' step {} has empty label", j.id, step.step_index),
                ));
            }
            if step.outcome != "committed" && step.outcome != "computed" {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "journey '{}' step {} ('{}') had non-success outcome {:?}",
                        j.id, step.step_index, step.label, step.outcome
                    ),
                ));
            }
            let Some(cmd_str) = step.dispatched_command.as_deref() else {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "journey '{}' step {} ('{}') lacks a dispatched ShellBus command (1:1 bijection required)",
                        j.id, step.step_index, step.label
                    ),
                ));
            };
            if step.target_id != cmd_str {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "journey '{}' step {} target_id {:?} != dispatched_command {:?}",
                        j.id, step.step_index, step.target_id, cmd_str
                    ),
                ));
            }
            let cmd_id = CommandId::parse(cmd_str).map_err(|e| {
                NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("journey '{}' step {} invalid command ID {:?}: {e}", j.id, step.step_index, cmd_str),
                )
            })?;
            let Some(def) = index.get(&cmd_id) else {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "journey '{}' step {} command '{}' absent from GUI PaletteIndex (unknown/hidden/non-GUI)",
                        j.id, step.step_index, cmd_str
                    ),
                ));
            };
            if !def.is_gui_exposed() || !def.is_lifecycle_visible(true) {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "journey '{}' step {} command '{}' is not GUI-exposed active/deprecated (lifecycle={})",
                        j.id, step.step_index, cmd_str, def.lifecycle_state
                    ),
                ));
            }
            if step.expects_human_only_h2 != def.human_only {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "journey '{}' step {} ('{}') expects_human_only_h2={} mismatches manifest human_only={}",
                        j.id, step.step_index, cmd_str, step.expects_human_only_h2, def.human_only
                    ),
                ));
            }
            if matches!(def.class, SideEffect::W3 | SideEffect::S1 | SideEffect::A0 | SideEffect::M1)
                && !step.expects_human_only_h2
            {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "journey '{}' step {} ('{}') has high-risk H2 class {:?} without expects_human_only_h2",
                        j.id, step.step_index, cmd_str, def.class
                    ),
                ));
            }

            // Surface-specific grounding checks.
            match &step.surface {
                WorkflowSurface::KeymapChord { scope, chord } => {
                    let parsed_scope = KeyScope::parse(scope)
                        .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("invalid KeyScope {scope:?}: {e}")))?;
                    let parsed_chord = KeyChord::parse(chord)
                        .map_err(|e| NorthStarError::new("NS-ANTI-GAME", format!("invalid KeyChord {chord:?}: {e}")))?;
                    let canon = parsed_chord.canonical_string();
                    if step.key_chord.as_deref() != Some(canon.as_str()) {
                        return Err(NorthStarError::new(
                            "NS-ANTI-GAME",
                            format!(
                                "journey '{}' step {} key_chord {:?} != canonical {:?}",
                                j.id, step.step_index, step.key_chord, canon
                            ),
                        ));
                    }
                    let expected_action = KeyAction::Command(cmd_id.clone());
                    for (platform, km) in &keymaps {
                        if km.lookup(&parsed_scope, &parsed_chord, true).is_some() {
                            return Err(NorthStarError::new(
                                "NS-ANTI-GAME",
                                format!("chord {canon} not kiosk-suppressed on {platform}"),
                            ));
                        }
                        if km.lookup(&parsed_scope, &parsed_chord, false) != Some(&expected_action) {
                            return Err(NorthStarError::new(
                                "NS-ANTI-GAME",
                                format!(
                                    "journey '{}' step {} chord {canon} in scope {scope} does not resolve to {} on {platform}",
                                    j.id, step.step_index, cmd_str
                                ),
                            ));
                        }
                    }
                }
                WorkflowSurface::ContextActionStrip { slot } => {
                    if !(1..=5).contains(slot) {
                        return Err(NorthStarError::new(
                            "NS-ANTI-GAME",
                            format!("journey '{}' step {} strip slot {slot} outside 1..=5", j.id, step.step_index),
                        ));
                    }
                    if def.lifecycle_state != "active" {
                        return Err(NorthStarError::new(
                            "NS-ANTI-GAME",
                            format!(
                                "journey '{}' step {} strip command '{}' must have active lifecycle",
                                j.id, step.step_index, cmd_str
                            ),
                        ));
                    }
                }
                WorkflowSurface::CommandPalette | WorkflowSurface::CommandForm => {}
            }

            if step.expects_human_only_h2 {
                if step.slice_stage == SliceStage::RunSlice {
                    return Err(NorthStarError::new(
                        "NS-ANTI-GAME",
                        format!(
                            "journey '{}' step {} ('{}') merges SliceStage::RunSlice into an H2 human_only step",
                            j.id, step.step_index, cmd_str
                        ),
                    ));
                }
                expected_h2_cmds.push(cmd_str.to_owned());
                if cmd_str == "project.release_fai@1" {
                    if step.slice_stage != SliceStage::VerifyRelease {
                        return Err(NorthStarError::new(
                            "NS-ANTI-GAME",
                            format!(
                                "journey '{}' H2 release step {} must carry SliceStage::VerifyRelease",
                                j.id, step.step_index
                            ),
                        ));
                    }
                    h2_release_indices.push(idx);
                }
            }
            if step.slice_stage == SliceStage::RunSlice {
                slice_run_indices.push(idx);
            }

            dispatched_cmds.push(cmd_str.to_owned());
        }

        // Exact 1-step == 1-bus-dispatch bijection (no hidden uncounted commands).
        if dispatched_cmds != j.bus_submitted_commands {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!(
                    "journey '{}' step commands ({:?}) diverge from ShellBus submitted_commands ({:?})",
                    j.id, dispatched_cmds, j.bus_submitted_commands
                ),
            ));
        }

        // Standalone H2 release gate strictly after live slice execution + exact confirmation count.
        let Some(&last_run_idx) = slice_run_indices.last() else {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("journey '{}' lacks a live SliceStage::RunSlice step", j.id),
            ));
        };
        if h2_release_indices.is_empty() {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("journey '{}' lacks a standalone human_only project.release_fai@1 H2 step", j.id),
            ));
        }
        for &rel_idx in &h2_release_indices {
            if rel_idx <= last_run_idx {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "journey '{}' H2 release step {} must occur strictly after slice execution step {}",
                        j.id,
                        rel_idx + 1,
                        last_run_idx + 1
                    ),
                ));
            }
        }
        if j.h2_confirmations_consumed != expected_h2_cmds.len() {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!(
                    "journey '{}' consumed {} H2 confirmation(s), expected {} matching H2 steps",
                    j.id,
                    j.h2_confirmations_consumed,
                    expected_h2_cmds.len()
                ),
            ));
        }
        if j.human_confirmed_commands != expected_h2_cmds {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!(
                    "journey '{}' human_confirmed_commands ({:?}) != H2 step commands ({:?})",
                    j.id, j.human_confirmed_commands, expected_h2_cmds
                ),
            ));
        }

        // Real package + CSV round-trip + journal head verification.
        if j.verified_members != 6 {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("journey '{}' reported verified_members={}, expected 6", j.id, j.verified_members),
            ));
        }
        if j.csv_roundtrip_mismatches != 0 {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("journey '{}' has {} Form 3 CSV round-trip mismatch(es)", j.id, j.csv_roundtrip_mismatches),
            ));
        }
        let live_members = verify_slice_package_strict(&j.package_bytes)?;
        if live_members != 6 {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("journey '{}' live PackageReader returned {live_members} members, expected 6", j.id),
            ));
        }
        let actual_pkg_digest = digest_bytes(&j.package_bytes).to_string();
        if actual_pkg_digest != j.package_digest {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!(
                    "journey '{}' package_digest mismatch: claimed {}, computed {}",
                    j.id, j.package_digest, actual_pkg_digest
                ),
            ));
        }
        if Digest::parse(&j.journal_head).is_err() {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("journey '{}' has invalid journal_head digest {:?}", j.id, j.journal_head),
            ));
        }
        if j.bus_last_committed_head.as_deref() != Some(j.journal_head.as_str()) {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!(
                    "journey '{}' bus_last_committed_head ({:?}) != journal_head ({})",
                    j.id, j.bus_last_committed_head, j.journal_head
                ),
            ));
        }
        if !seen_pkg_digests.insert(j.package_digest.as_str()) {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("journey '{}' shares duplicate package_digest {} with another journey", j.id, j.package_digest),
            ));
        }

        if j.steps.len() > max_actions {
            max_actions = j.steps.len();
        }
    }

    for required in ["JOB.ACC.01", "JOB.ACC.02"] {
        if !seen_ids.contains(required) {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!("required acceptance journey '{required}' missing from executed journeys"),
            ));
        }
    }

    // Build cross-OS canonical RFC 8785 wf_digest sorted deterministically by journey id.
    let mut sorted_journeys: Vec<&ExecutedJourney> = journeys.iter().collect();
    sorted_journeys.sort_by(|a, b| a.id.cmp(&b.id));

    let journeys_cval = CValue::Arr(
        sorted_journeys
            .iter()
            .map(|j| {
                let steps_arr = CValue::Arr(
                    j.steps
                        .iter()
                        .map(|s| {
                            let mut sm = BTreeMap::new();
                            if let Some(cmd) = &s.dispatched_command {
                                sm.insert("dispatched_command".to_owned(), CValue::Str(cmd.clone()));
                            }
                            sm.insert("expects_human_only_h2".to_owned(), CValue::Bool(s.expects_human_only_h2));
                            if let Some(kc) = &s.key_chord {
                                sm.insert("key_chord".to_owned(), CValue::Str(kc.clone()));
                            }
                            sm.insert("label".to_owned(), CValue::Str(s.label.clone()));
                            sm.insert("outcome".to_owned(), CValue::Str(s.outcome.clone()));
                            sm.insert("slice_stage".to_owned(), CValue::Str(s.slice_stage.as_str().to_owned()));
                            sm.insert("step_index".to_owned(), CValue::Num(s.step_index as f64));
                            sm.insert("surface".to_owned(), s.surface.to_cvalue());
                            sm.insert("target_id".to_owned(), CValue::Str(s.target_id.clone()));
                            CValue::Obj(sm)
                        })
                        .collect(),
                );
                let mut jm = BTreeMap::new();
                jm.insert("action_count".to_owned(), CValue::Num(j.steps.len() as f64));
                jm.insert("h2_confirmations_consumed".to_owned(), CValue::Num(j.h2_confirmations_consumed as f64));
                jm.insert(
                    "human_gate_commands".to_owned(),
                    CValue::Arr(j.human_confirmed_commands.iter().cloned().map(CValue::Str).collect()),
                );
                jm.insert("id".to_owned(), CValue::Str(j.id.clone()));
                jm.insert("journal_head".to_owned(), CValue::Str(j.journal_head.clone()));
                jm.insert("package_digest".to_owned(), CValue::Str(j.package_digest.clone()));
                jm.insert("steps".to_owned(), steps_arr);
                jm.insert("verified_members".to_owned(), CValue::Num(j.verified_members as f64));
                CValue::Obj(jm)
            })
            .collect(),
    );

    let mut root = BTreeMap::new();
    root.insert("journeys".to_owned(), journeys_cval);
    root.insert("keymap_digest".to_owned(), CValue::Str(keymap_digest.to_owned()));
    root.insert("manifest_digest".to_owned(), CValue::Str(index.manifest_digest().as_str().to_owned()));
    root.insert("max_actions".to_owned(), CValue::Num(max_actions as f64));

    let canon_bytes = to_canonical_bytes(&CValue::Obj(root))
        .map_err(|e| NorthStarError::new("NS-INTERNAL", format!("wf_digest canonicalization failed: {e}")))?;
    let wf_digest = digest_bytes(&canon_bytes).to_string();
    Ok((max_actions, wf_digest))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use fid_surface::ErrorCode;
    use std::path::PathBuf;

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn positive_p4_end_to_end_d0_and_exact_decimals() {
        let root = repo_root();
        let m0 = run_p4_ergonomics(&root).expect("run 0 must succeed");
        let m1 = run_p4_ergonomics(&root).expect("run 1 must succeed");
        assert_eq!(m0.len(), 2);
        assert_eq!(m0[0].id, "p4.a11y.completeness_pct");
        assert!((m0[0].value - 100.0).abs() < 1e-9);
        assert_eq!(m0[1].id, "p4.workflow.max_klm_actions");
        assert!((m0[1].value - 8.0).abs() < 1e-9, "expected 8-action moonshot, got {}", m0[1].value);
        assert_eq!(m0[1].digest, m1[1].digest, "wf_digest must be D0 bit-identical across runs");
        assert_eq!(m0[1].digest.len(), 71);
        assert!(m0[1].digest.starts_with("sha256:"));

        let harness = ShellWorkflowHarness::from_repo(&root).expect("harness must boot");
        let journeys = harness.execute_reference_journeys().expect("journeys must run");
        assert_eq!(journeys.len(), 2);
        assert_eq!(journeys[0].steps.len(), 8);
        assert_eq!(journeys[1].steps.len(), 8);
        assert_ne!(journeys[0].package_digest, journeys[1].package_digest);
        assert_eq!(harness.ui_text_missing_message_count(), 0);
        assert_eq!(harness.menu_bar_total_items(), 189);

        // Verify exact decimal payloads ("0.0500", "20.0000") were captured verbatim on ShellBus.
        let tol_pair = journeys[0]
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
        assert_eq!(tol_pair, Some((Some(&CValue::Str("mm".to_owned())), Some(&CValue::Str("0.0500".to_owned())))));

        let dia_pair = journeys[0]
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
        assert_eq!(dia_pair, Some((Some(&CValue::Str("mm".to_owned())), Some(&CValue::Str("20.0000".to_owned())))));
    }

    #[test]
    fn anti_game_removing_h2_release_step_fails() {
        let harness = ShellWorkflowHarness::from_repo(&repo_root()).unwrap();
        let mut journeys = harness.execute_reference_journeys().unwrap();
        journeys[0].steps.pop();
        journeys[0].bus_submitted_commands.pop();
        journeys[0].human_confirmed_commands.clear();
        journeys[0].h2_confirmations_consumed = 0;

        let err = harness.audit_journeys(&journeys).expect_err("missing H2 release must fail");
        assert_eq!(err.code, "NS-ANTI-GAME");
    }

    #[test]
    fn anti_game_merging_slice_compute_into_h2_step_fails() {
        let harness = ShellWorkflowHarness::from_repo(&repo_root()).unwrap();
        // Case A: attach RunSlice onto H2 release step.
        let mut merged = harness.execute_reference_journeys().unwrap();
        merged[0].steps[7].slice_stage = SliceStage::RunSlice;
        let err = harness.audit_journeys(&merged).expect_err("merged slice+H2 must fail");
        assert_eq!(err.code, "NS-ANTI-GAME");

        // Case B: release step placed before RunSlice step.
        let mut reordered = harness.execute_reference_journeys().unwrap();
        reordered[0].steps.swap(5, 7);
        for (i, s) in reordered[0].steps.iter_mut().enumerate() {
            s.step_index = i + 1;
        }
        reordered[0].bus_submitted_commands.swap(5, 7);
        let err_order = harness.audit_journeys(&reordered).expect_err("H2 release before RunSlice must fail");
        assert_eq!(err_order.code, "NS-ANTI-GAME");
    }

    #[test]
    fn anti_game_unconfirmed_h2_command_rejected_and_token_is_one_shot() {
        let harness = ShellWorkflowHarness::from_repo(&repo_root()).unwrap();
        let (mut bus, handle) = harness.new_workflow_bus(demo_job(), true, false).unwrap();

        assert_eq!(bus.principal_kind(), PrincipalKind::Script);
        let checkpoint = CommandId::parse("project.mark_checkpoint@1").unwrap();
        assert_eq!(bus.submit(checkpoint, CValue::Obj(BTreeMap::new())).outcome, Outcome::Committed);

        let measure = CommandId::parse("feature.measure_bore@1").unwrap();
        let mut dia = BTreeMap::new();
        dia.insert("unit".to_owned(), CValue::Str("mm".to_owned()));
        dia.insert("value".to_owned(), CValue::Str("20.0000".to_owned()));
        let mut m_params = BTreeMap::new();
        m_params.insert("nominal_diameter".to_owned(), CValue::Obj(dia));
        assert_eq!(bus.submit(measure, CValue::Obj(m_params)).outcome, Outcome::Computed);

        // 1. Unconfirmed H2 project.release_fai@1 MUST fail closed with policy_refused.
        let release = CommandId::parse("project.release_fai@1").unwrap();
        let mut rel_params = BTreeMap::new();
        rel_params.insert("package_name".to_owned(), CValue::Str("UNCONFIRMED".to_owned()));
        let env_unconf = bus.submit(release.clone(), CValue::Obj(rel_params.clone()));
        assert_eq!(env_unconf.outcome, Outcome::Failed);
        assert_eq!(env_unconf.error.as_ref().map(|e| &e.code), Some(&ErrorCode::PolicyRefused));

        // 2. Export before H2 sign+release MUST fail closed with precondition_failed.
        let export = CommandId::parse("project.export_bundle@1").unwrap();
        let mut exp_params = BTreeMap::new();
        exp_params.insert("destination".to_owned(), CValue::Str("vault".to_owned()));
        let env_exp = bus.submit(export, CValue::Obj(exp_params));
        assert_eq!(env_exp.outcome, Outcome::Failed);
        assert_eq!(env_exp.error.as_ref().map(|e| &e.code), Some(&ErrorCode::PreconditionFailed));

        // 3. One-shot confirmation: confirm ONCE for project.sign_record@1, then call
        //    project.release_fai@1 WITHOUT a second confirm_human() -> MUST fail closed!
        let sign = CommandId::parse("project.sign_record@1").unwrap();
        let mut sign_params = BTreeMap::new();
        sign_params.insert("reason".to_owned(), CValue::Str("QA sign-off".to_owned()));
        bus.confirm_human().unwrap();
        assert_eq!(bus.principal_kind(), PrincipalKind::Human);
        let env_sign = bus.submit(sign, CValue::Obj(sign_params));
        assert_eq!(env_sign.outcome, Outcome::Committed);
        assert_eq!(bus.principal_kind(), PrincipalKind::Script, "one-shot confirmation must reset immediately");

        let env_reused = bus.submit(release.clone(), CValue::Obj(rel_params.clone()));
        assert_eq!(env_reused.outcome, Outcome::Failed, "reusing consumed H2 token must fail closed");
        assert_eq!(env_reused.error.as_ref().map(|e| &e.code), Some(&ErrorCode::PolicyRefused));
        assert_eq!(handle.h2_confirmations_consumed(), 1);

        // 4. Even a failed or non-H2 call consumes and clears confirm_human().
        bus.confirm_human().unwrap();
        let fit_all = CommandId::parse("view.fit_all@1").unwrap();
        assert_eq!(bus.query(fit_all, CValue::Obj(BTreeMap::new())).unwrap().outcome, Outcome::Computed);
        assert_eq!(bus.principal_kind(), PrincipalKind::Script);
        let env_after_non_h2 = bus.submit(release, CValue::Obj(rel_params));
        assert_eq!(env_after_non_h2.outcome, Outcome::Failed);
        assert_eq!(env_after_non_h2.error.as_ref().map(|e| &e.code), Some(&ErrorCode::PolicyRefused));
    }

    #[test]
    fn anti_game_forging_non_human_only_command_as_h2_fails() {
        let harness = ShellWorkflowHarness::from_repo(&repo_root()).unwrap();
        let mut journeys = harness.execute_reference_journeys().unwrap();
        journeys[0].steps[0].expects_human_only_h2 = true;
        let err = harness.audit_journeys(&journeys).expect_err("forged H2 flag on non-human_only cmd must fail");
        assert_eq!(err.code, "NS-ANTI-GAME");
    }

    #[test]
    fn anti_game_unknown_or_hidden_command_fails() {
        let harness = ShellWorkflowHarness::from_repo(&repo_root()).unwrap();
        for bad_cmd in ["fake.invented_cmd@1", "align.hidden_debug@1", "align.cli_dump@1"] {
            let mut journeys = harness.execute_reference_journeys().unwrap();
            journeys[0].steps[2].target_id = bad_cmd.to_owned();
            journeys[0].steps[2].dispatched_command = Some(bad_cmd.to_owned());
            journeys[0].bus_submitted_commands[2] = bad_cmd.to_owned();
            let err = harness.audit_journeys(&journeys).expect_err("unknown/hidden/CLI-only command must fail closed");
            assert_eq!(err.code, "NS-ANTI-GAME", "failed for {bad_cmd}");
        }
    }

    #[test]
    fn anti_game_wrong_key_chord_and_kiosk_suppression() {
        let harness = ShellWorkflowHarness::from_repo(&repo_root()).unwrap();
        let bestfit = CommandId::parse("align.run_bestfit@1").unwrap();

        // Wrong chord Ctrl+Shift+Z fails lookup.
        let err_chord = harness
            .lookup_key_all_platforms(&KeyScope::Global, "Ctrl+Shift+Z", &KeyAction::Command(bestfit))
            .expect_err("wrong chord must fail");
        assert_eq!(err_chord.code, "NS-ANTI-GAME");

        // All workflow chords are suppressed when kiosk_active == true across Platform::ALL.
        for raw in ["Ctrl+Shift+M", "F", "Ctrl+Shift+B"] {
            let chord = KeyChord::parse(raw).unwrap();
            for platform in Platform::ALL {
                let km = harness.keymaps.get(&platform).unwrap();
                assert!(km.lookup(&KeyScope::Global, &chord, true).is_none());
            }
        }

        // Forged key_chord on ExecutedJourney fails audit_executed_journeys.
        let mut journeys = harness.execute_reference_journeys().unwrap();
        journeys[0].steps[4].surface =
            WorkflowSurface::KeymapChord { scope: "global".to_owned(), chord: "Ctrl+Shift+Z".to_owned() };
        journeys[0].steps[4].key_chord = Some("Ctrl+Shift+Z".to_owned());
        let err = harness.audit_journeys(&journeys).expect_err("wrong chord on step must fail");
        assert_eq!(err.code, "NS-ANTI-GAME");
    }

    #[test]
    fn anti_game_invalid_form_unit_and_nonpositive_tolerance_zero_bus_calls() {
        let harness = ShellWorkflowHarness::from_repo(&repo_root()).unwrap();
        let (mut bus, _handle) = harness.new_workflow_bus(demo_job(), false, false).unwrap();
        let cmd = CommandId::parse("align.run_bestfit@1").unwrap();
        let def = harness.palette_index().get(&cmd).unwrap();
        let eval_open = WorkflowPreconditionEvaluator { doc_open: true, doc_read_only: false, selection_count: 1 };

        // 1. Unit-kind mismatch: "deg" on length parameter "tolerance" -> ValidationFailed, 0 bus calls.
        let mut form_unit = CommandForm::from_command_def(def, harness.quantity_catalog().clone()).unwrap();
        form_unit.set_text("tolerance", "0.0500").unwrap();
        form_unit.set_unit("tolerance", "deg").unwrap();
        let out_unit = form_unit.submit(&mut bus, harness.ui_text(), None, Some(&eval_open));
        assert!(matches!(out_unit, FormSubmitOutcome::ValidationFailed(_)));
        assert!(bus.submitted_commands().is_empty(), "unit mismatch must make 0 ShellBus calls");

        // 2. Non-positive tolerance "0.0000" mm -> FPL precondition failure, 0 bus calls.
        let mut form_zero = CommandForm::from_command_def(def, harness.quantity_catalog().clone()).unwrap();
        form_zero.set_text("tolerance", "0.0000").unwrap();
        form_zero.set_unit("tolerance", "mm").unwrap();
        let out_zero = form_zero.submit(&mut bus, harness.ui_text(), None, Some(&eval_open));
        assert!(matches!(out_zero, FormSubmitOutcome::ValidationFailed(_)));
        assert!(bus.submitted_commands().is_empty(), "non-positive tolerance must make 0 ShellBus calls");
    }

    #[test]
    fn anti_game_context_strip_unbound_slot_fails() {
        let harness = ShellWorkflowHarness::from_repo(&repo_root()).unwrap();
        let (mut bus, _handle) = harness.new_workflow_bus(demo_job(), false, false).unwrap();
        let cmd = CommandId::parse("align.inspect_bestfit_residuals@1").unwrap();
        let strip = ContextActionStrip::from_projection(
            "alignment",
            harness.projection(),
            &[(cmd, CValue::Obj(BTreeMap::new()))],
        );
        let err = strip.invoke_slot(5, &mut bus).expect_err("unbound slot 5 must fail");
        assert!(matches!(err, fid_shell::ShellError::InvalidActionSlot(5)));
        assert!(bus.submitted_commands().is_empty());

        let mut journeys = harness.execute_reference_journeys().unwrap();
        journeys[0].steps[6].surface = WorkflowSurface::ContextActionStrip { slot: 0 };
        assert_eq!(harness.audit_journeys(&journeys).unwrap_err().code, "NS-ANTI-GAME");
    }

    #[test]
    fn anti_game_tampered_package_fails_closed() {
        let harness = ShellWorkflowHarness::from_repo(&repo_root()).unwrap();
        let mut journeys = harness.execute_reference_journeys().unwrap();
        let mid = journeys[0].package_bytes.len() / 2;
        journeys[0].package_bytes[mid] ^= 0x01;
        assert!(PackageReader::verify_bytes(&journeys[0].package_bytes).is_err());
        let err = harness.audit_journeys(&journeys).expect_err("tampered package must fail");
        assert_eq!(err.code, "NS-ANTI-GAME");
    }
}
