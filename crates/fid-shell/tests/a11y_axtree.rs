//! End-to-end automated acceptance tests for `VIZ.SHELL.A11Y.AXTREE` (`REQ-001`..`REQ-007`,
//! `AC-1`..`AC-5`), out-of-process `fid-northstar audit-ui --require-matrix --json` across BOTH
//! `Canonical` and `AccessKitTreeUpdate` projections, 4 negative falsifiability controls, and
//! `10^4`-node performance verification.

#![cfg(not(target_family = "wasm"))]
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_journal::verify::{verify_store, VerifyOptions};
use fid_project_cmd::lifecycle::read_store_identity;
use fid_shell::export::{export_audit_matrix_with_a11y_format, A11yExportFormat, MATRIX_SCALES_PCT};
use fid_shell::{
    AccessKitRole, AxAction, AxBounds, AxDiagnostic, AxFocusTracker, AxNodeSpec, AxPlatformAdapter, AxPositionMeta,
    AxRole, AxTree, AxTreeBuilder, AxTreeError, CheckedState, DialogSpec, DockArea, DockHost, EvaluationBasis,
    HeadlessPlatformAdapter, InspectionOptions, MenuEntry, MessageId, OsScaleFactor, PanelDecl, PanelHost, PanelId,
    PanelScaleContext, PlatformTarget, ReasonCode, StandardsRef, UiScale, UiStyleToken, WidgetId,
    ACCESSKIT_ROOT_TREE_ID, MAX_SAFE_NODE_ID, REDACTED_VALUE, SHELL_WINDOW_ID,
};
use fid_store::{OpenMode, ProjectLocation, Store};
use fid_types::CommandId;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Instant, SystemTime};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("workspace root").to_path_buf()
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("fid-shell-a11y-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp test dir");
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

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("create dest dir");
    for entry in fs::read_dir(src).expect("read src dir") {
        let entry = entry.expect("dir entry");
        let ty = entry.file_type().expect("file type");
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dst_path);
        } else {
            fs::copy(entry.path(), dst_path).expect("copy fixture file");
        }
    }
}

fn collect_relative_files(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
    for entry in fs::read_dir(dir).expect("read dir") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.is_dir() {
            collect_relative_files(root, &path, out);
        } else {
            let rel = path.strip_prefix(root).expect("strip prefix").to_string_lossy().replace('\\', "/");
            out.insert(rel, fs::read(&path).expect("read file"));
        }
    }
}

fn max_mtime_in_tree(path: &Path) -> Option<SystemTime> {
    let meta = fs::metadata(path).ok()?;
    let mut best = meta.modified().ok();
    if meta.is_dir() {
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                if let Some(child_t) = max_mtime_in_tree(&entry.path()) {
                    best = Some(match best {
                        Some(cur) if cur >= child_t => cur,
                        _ => child_t,
                    });
                }
            }
        }
    }
    best
}

fn is_crate_bin_fresh(bin: &Path, root: &Path, crate_dir_name: &str) -> bool {
    let Ok(bin_mtime) = fs::metadata(bin).and_then(|m| m.modified()) else {
        return false;
    };
    let crate_dir = root.join("crates").join(crate_dir_name);
    let cargo_mtime = max_mtime_in_tree(&crate_dir.join("Cargo.toml"));
    let src_mtime = max_mtime_in_tree(&crate_dir.join("src"));
    let latest_src = match (cargo_mtime, src_mtime) {
        (Some(a), Some(b)) => a.max(b),
        (Some(a), None) | (None, Some(a)) => a,
        (None, None) => return false,
    };
    bin_mtime >= latest_src
}

fn sibling_bin_candidates(cur_exe: Option<&Path>, root: &Path, bin_stem: &str, exe_suffix: &str) -> Vec<PathBuf> {
    let bin_name = format!("{bin_stem}{exe_suffix}");
    let mut candidates = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !candidates.contains(&path) {
            candidates.push(path);
        }
    };

    let mut detected_profile: Option<&'static str> = None;
    if let Some(exe) = cur_exe {
        for ancestor in exe.ancestors().skip(1) {
            let Some(name) = ancestor.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name == "build" || name == "deps" {
                if let Some(profile_dir) = ancestor.parent() {
                    push_unique(profile_dir.join(&bin_name));
                    let profile_name = profile_dir.file_name().and_then(|n| n.to_str());
                    if let Some(target_base) = profile_dir.parent() {
                        match profile_name {
                            Some("release") => {
                                detected_profile = Some("release");
                                push_unique(target_base.join("debug").join(&bin_name));
                            }
                            Some("debug") => {
                                detected_profile = Some("debug");
                                push_unique(target_base.join("release").join(&bin_name));
                            }
                            _ => {
                                push_unique(target_base.join("debug").join(&bin_name));
                                push_unique(target_base.join("release").join(&bin_name));
                            }
                        }
                    }
                    break;
                }
            }
            if name == "debug" || name == "release" {
                let primary = if name == "release" { "release" } else { "debug" };
                let secondary = if primary == "release" { "debug" } else { "release" };
                detected_profile = Some(primary);
                push_unique(ancestor.join(&bin_name));
                if let Some(target_base) = ancestor.parent() {
                    push_unique(target_base.join(secondary).join(&bin_name));
                }
                break;
            }
        }
    }

    let (primary_profile, secondary_profile) = match detected_profile {
        Some("release") => ("release", "debug"),
        _ => ("debug", "release"),
    };
    let ws_target = root.join("target");
    push_unique(ws_target.join(primary_profile).join(&bin_name));
    push_unique(ws_target.join(secondary_profile).join(&bin_name));
    candidates
}

fn resolve_fid_northstar_bin() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let exe_suffix = std::env::consts::EXE_SUFFIX;
        let root = repo_root();
        if let Some(override_path) = std::env::var_os("FID_NORTHSTAR_BIN") {
            let p = PathBuf::from(override_path);
            if p.is_file() {
                return p;
            }
        }
        let cur_exe = std::env::current_exe().ok();
        for candidate in sibling_bin_candidates(cur_exe.as_deref(), &root, "fid-northstar", exe_suffix) {
            if candidate.is_file() && is_crate_bin_fresh(&candidate, &root, "fid-northstar") {
                return candidate;
            }
        }
        let isolated_target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("fid-northstar-isolated-build");
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let out = Command::new(&cargo)
            .args(["build", "--offline", "--locked", "-q", "--manifest-path"])
            .arg(root.join("Cargo.toml"))
            .args(["-p", "fid-northstar", "--bin", "fid-northstar", "--target-dir"])
            .arg(&isolated_target)
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove("RUSTC_WRAPPER")
            .env_remove("RUSTC_WORKSPACE_WRAPPER")
            .stdin(Stdio::null())
            .output()
            .expect("build fid-northstar");
        assert!(out.status.success(), "cargo build -p fid-northstar failed:\n{}", String::from_utf8_lossy(&out.stderr));
        isolated_target.join("debug").join(format!("fid-northstar{exe_suffix}"))
    })
}

fn run_audit_ui(artifact_dir: &Path, require_matrix: bool) -> (Option<i32>, String, String) {
    let mut cmd = Command::new(resolve_fid_northstar_bin());
    cmd.arg("audit-ui").arg(artifact_dir);
    if require_matrix {
        cmd.arg("--require-matrix");
    }
    cmd.arg("--json").stdin(Stdio::null());
    let output = cmd.output().expect("spawn fid-northstar audit-ui");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

// ------------------------------------------------------------------ AC-1: Cross-Session Stability & Golden Fixture

#[test]
fn ac1_min_fid_demo_panels_two_sessions_match_ids_min_json() {
    let root = repo_root();
    let fixture_src = root.join("fixtures/projects/min.fid");
    assert!(fixture_src.is_dir(), "expected fixtures/projects/min.fid");
    assert!(!fixture_src.join("lock").exists(), "min.fid fixture must not contain lock");

    let run_session = |session_tag: &str, gpu_ctx_id: u64| -> (Vec<String>, Vec<u8>, Vec<u8>) {
        let tmp = TempDirGuard::new(session_tag);
        let project_dir = tmp.path().join("min.fid");
        copy_dir_recursive(&fixture_src, &project_dir);

        let (loc, _lock) = ProjectLocation::open(&project_dir, OpenMode::Read).expect("open min.fid location");
        assert_eq!(loc.uuid(), "01936f00-0000-7000-8000-000000000001");

        let store = Store::open(&project_dir, OpenMode::Read).expect("open min.fid store");
        let report = verify_store(&store, "record", &VerifyOptions::default()).expect("verify min.fid");
        assert!(report.ok(), "min.fid journal verification failed: {:?}", report.failure);
        assert_eq!(report.checked.entries, 2);
        let identity = read_store_identity(&store).expect("read_store_identity");
        assert_eq!(identity.project().to_string(), "01936f00-0000-7000-8000-000000000001");
        drop(store);

        let mut host = DockHost::new(gpu_ctx_id);
        host.register_demo_panels().expect("register demo panels");
        let tree = host.build_ax_tree(PanelScaleContext::default(), None).expect("build AxTree");
        tree.assert_no_duplicates().expect("demo panels must have zero duplicate widget IDs");
        tree.verify_projection_parity().expect("inspection and platform projections must match by ID");

        let insp = tree.to_inspection_tree(InspectionOptions::default());
        let insp_bytes = insp.to_canonical_json().expect("serialize inspection tree");
        let ak_bytes = tree.to_accesskit_update().to_canonical_json().expect("serialize AccessKit update");
        (insp.widget_ids(), insp_bytes, ak_bytes)
    };

    let (ids_s1, insp_s1, ak_s1) = run_session("ac1-session-1", 101);
    let (ids_s2, insp_s2, ak_s2) = run_session("ac1-session-2", 202);

    assert_eq!(ids_s1, ids_s2, "AC-1: widget IDs must be identical across independent sessions");
    assert_eq!(insp_s1, insp_s2, "AC-1: inspection canonical JSON must be byte-identical across sessions");
    assert_eq!(ak_s1, ak_s2, "AC-1: AccessKit TreeUpdate JSON must be byte-identical across sessions");
    assert_eq!(ids_s1.len(), 22);

    // Match fixtures/viz/a11y/ids-min.json byte-for-byte.
    let golden_path = root.join("fixtures/viz/a11y/ids-min.json");
    let golden_bytes = fs::read(&golden_path).expect("read fixtures/viz/a11y/ids-min.json");
    assert!(!golden_bytes.contains(&b'\r'), "ids-min.json must be LF-free / CRLF-free canonical JSON");

    let mut actual_payload = BTreeMap::new();
    actual_payload.insert("fixture".to_string(), CValue::Str("fixtures/projects/min.fid".to_string()));
    actual_payload.insert("format".to_string(), CValue::Str("fid.a11y.ids".to_string()));
    actual_payload.insert("project_uuid".to_string(), CValue::Str("01936f00-0000-7000-8000-000000000001".to_string()));
    actual_payload.insert("version".to_string(), CValue::Num(1.0));
    actual_payload.insert("widget_ids".to_string(), CValue::Arr(ids_s1.into_iter().map(CValue::Str).collect()));
    let actual_bytes = to_canonical_bytes(&CValue::Obj(actual_payload)).expect("canonicalize actual ids payload");
    assert_eq!(
        actual_bytes, golden_bytes,
        "AC-1: demo panel widget IDs must match fixtures/viz/a11y/ids-min.json byte-for-byte"
    );
}

// ------------------------------------------------------------------ AC-2 & REQ-004..006: Metrology Roles, Attrs, Secrets, C6

#[test]
fn ac2_not_decidable_row_metrology_roles_attrs_standards_ref_and_secret_redaction() {
    let mut host = DockHost::new(1);
    let results_pid = PanelId::parse("viz.results_ac2").expect("panel id");
    let inspector_pid = PanelId::parse("viz.inspector_ac2").expect("inspector panel id");

    host.register(PanelDecl {
        id: results_pid.clone(),
        owning_crate: "fid-shell".to_string(),
        title: MessageId::parse("panel.viz.results.title").unwrap(),
        default_area: DockArea::Bottom,
        is_viewport: false,
        redact_in_capture: false,
        render: Box::new(|ui| {
            use fid_shell::{KernelFormattedValue, UntrustedText};
            ui.heading(
                "title",
                UntrustedText::from_content("Results & Metrology"),
                MessageId::parse("panel.viz.results.title").ok(),
            );
            ui.table("characteristics", UntrustedText::from_content("Characteristic Results"), "2 rows", |tbl| {
                tbl.column_header("col_char", UntrustedText::from_content("Characteristic"), "column 1");
                tbl.column_header("col_val", UntrustedText::from_content("Value"), "column 2");

                // AC-2: NOT_DECIDABLE row with decide.rule_missing, basis, entity_id, and Why? action carrying command.
                tbl.ax_not_decidable(
                    "char_pos_b",
                    UntrustedText::from_content("Position B — NOT_DECIDABLE"),
                    ReasonCode::parse("decide.rule_missing").unwrap(),
                    EvaluationBasis::ResultsOnly,
                    "char-pos-b-001",
                    MessageId::parse("results.status.not_decidable").ok(),
                    |row| {
                        row.ax_action(
                            "why",
                            UntrustedText::from_content("Why?"),
                            CommandId::parse("explain.result@1").unwrap(),
                            "enabled",
                        );
                    },
                );

                // Value of record inside Table -> AccessKit Cell + ReadOnly + roleDescription="value_of_record".
                tbl.ax_table_row("row_bore", UntrustedText::from_content("Bore Dia"), Some("char-bore-001"), |row| {
                    row.row_header("hdr", UntrustedText::from_content("Bore Dia"), "row 2");
                    row.ax_value_of_record(
                        "actual",
                        UntrustedText::from_content("Actual Bore Diameter"),
                        KernelFormattedValue::from_kernel_string("12.0000").unwrap(),
                        EvaluationBasis::Points,
                        "char-bore-001",
                        MessageId::parse("results.col.actual").ok(),
                    );
                });
            });

            // Catalogued state + fix action (VIZ.SHELL.TREE.PROBLEMS).
            ui.ax_catalogued_state(
                "prob_unc",
                UntrustedText::from_content("Uncertainty missing"),
                ReasonCode::parse("unc.u_missing").unwrap(),
                Some("char-bore-001"),
                MessageId::parse("problems.unc.missing").ok(),
                |prob| {
                    prob.ax_action(
                        "propagate",
                        UntrustedText::from_content("Propagate Uncertainty"),
                        CommandId::parse("unc.propagate_auto@1").unwrap(),
                        "enabled",
                    );
                },
            );

            // Explanation widget with structured StandardsRef + MessageId (REQ-006, CONSTITUTION §5).
            ui.ax_explanation(
                "why_rule",
                UntrustedText::from_content("ISO decision rule citation"),
                StandardsRef::new("ISO 14253-1", "2017", "5.2").unwrap(),
                MessageId::parse("why.rule.iso14253").unwrap(),
                Some("char-pos-b-001"),
            );

            // Status chip + untrusted C6 bidi label test.
            ui.ax_status_chip(
                "chip_nc",
                "[X]",
                UntrustedText::from_content("NONCONFORMS\u{202E}spoof"),
                UiStyleToken::StatusNonconforms,
                UiStyleToken::SurfaceRaised,
                MessageId::parse("status.nonconforms").ok(),
                None,
            );
        }),
    })
    .unwrap();

    host.register(PanelDecl {
        id: inspector_pid.clone(),
        owning_crate: "fid-shell".to_string(),
        title: MessageId::parse("panel.viz.inspector.title").unwrap(),
        default_area: DockArea::Right,
        is_viewport: false,
        redact_in_capture: false,
        render: Box::new(|ui| {
            use fid_shell::{KernelFormattedValue, UntrustedText};
            ui.heading(
                "title",
                UntrustedText::from_content("Inspector"),
                MessageId::parse("panel.viz.inspector.title").ok(),
            );
            // ValueOfRecord OUTSIDE Table -> MUST map to AccessKit Label (NEVER orphan Cell!).
            ui.ax_value_of_record(
                "measured_outside",
                UntrustedText::from_content("Measured Diameter"),
                KernelFormattedValue::from_kernel_string("12.0000").unwrap(),
                EvaluationBasis::Features,
                "char-bore-001",
                None,
            );
            // Secret text field -> redacted in inspection, PasswordInput with omitted value in AccessKit.
            ui.ax_text_field(
                "api_key",
                UntrustedText::from_content("API Secret Token"),
                "s3cr3t-live-key-9876",
                true,
                false,
                None,
            );
            // CommandId key preserving `@` (`VIZ.SHELL.PALETTE.FORMS` REQ-005).
            ui.with_scope("align.run_bestfit@1", |form| {
                form.ax_text_field(
                    "tolerance",
                    UntrustedText::from_content("Tolerance (mm)"),
                    "0.0500",
                    false,
                    false,
                    None,
                );
                form.ax_checkbox(
                    "clamp",
                    UntrustedText::from_content("Clamp outliers"),
                    CheckedState::Mixed,
                    Some(CommandId::parse("align.run_bestfit@1").unwrap()),
                    None,
                );
                form.ax_combobox(
                    "method",
                    UntrustedText::from_content("Fit method"),
                    "Gaussian",
                    false,
                    Some(CommandId::parse("align.run_bestfit@1").unwrap()),
                    None,
                );
            });
            ui.ax_list("palette", UntrustedText::from_content("Commands"), "2 items", |list| {
                list.ax_list_item(
                    "cmd_fit",
                    UntrustedText::from_content("Fit View"),
                    Some(CommandId::parse("view.fit@1").unwrap()),
                    true,
                    Some(true),
                    "enabled",
                );
                list.ax_list_item(
                    "cmd_locked",
                    UntrustedText::from_content("Commit Plan"),
                    Some(CommandId::parse("plan.commit@1").unwrap()),
                    false,
                    Some(false),
                    "disabled: read-only",
                );
            });
            ui.tree("mini_tree", UntrustedText::from_content("Elements"), "1 item", |t| {
                t.ax_tree_item(
                    "feat_1",
                    UntrustedText::from_content("Cylinder 1"),
                    true,
                    Some(true),
                    Some("feat-cyl-01"),
                    "expanded",
                );
            });
        }),
    })
    .unwrap();

    let tree = host.build_ax_tree(PanelScaleContext::default(), None).expect("build AxTree");
    tree.assert_no_duplicates().expect("zero duplicates");
    tree.verify_projection_parity().expect("projection parity");

    let insp = tree.to_inspection_tree(InspectionOptions::default());
    let insp_json = String::from_utf8(insp.to_canonical_json().unwrap()).unwrap();
    let ak_update = tree.to_accesskit_update();
    let ak_json = String::from_utf8(ak_update.to_canonical_json().unwrap()).unwrap();

    // AC-2 assertions on NOT_DECIDABLE row and its Why? child action.
    let nd = insp.get_str("viz.results_ac2/char_pos_b").expect("not_decidable node");
    assert_eq!(nd.role, AxRole::NotDecidable);
    assert_eq!(nd.attrs.reason_code.as_deref(), Some("decide.rule_missing"));
    assert_eq!(nd.attrs.basis, Some(EvaluationBasis::ResultsOnly));
    assert_eq!(nd.attrs.entity_id.as_deref(), Some("char-pos-b-001"));
    assert_eq!(nd.attrs.message_id.as_ref().map(MessageId::as_str), Some("results.status.not_decidable"));

    let why = insp.get_str("viz.results_ac2/char_pos_b/why").expect("Why? action node");
    assert_eq!(why.role, AxRole::Button);
    assert_eq!(why.parent_id.as_ref().map(WidgetId::as_str), Some("viz.results_ac2/char_pos_b"));
    assert_eq!(why.attrs.command.as_ref().map(CommandId::as_str), Some("explain.result@1"));
    assert!(why.interactive && why.keyboard_focusable);
    assert!(why.actions.contains(&AxAction::Click) && why.actions.contains(&AxAction::Focus));

    let locked = insp.get_str("viz.inspector_ac2/cmd_locked").expect("disabled list item");
    assert!(!locked.enabled && !locked.interactive && !locked.keyboard_focusable);
    assert!(locked.actions.is_empty(), "disabled item must expose zero live actions");

    // ValueOfRecord inside Table vs outside Table.
    let vor_in_table = insp.get_str("viz.results_ac2/row_bore/actual").expect("vor in table");
    assert_eq!(vor_in_table.role, AxRole::ValueOfRecord);
    assert_eq!(vor_in_table.value.as_deref(), Some("12.0000"));
    assert_eq!(vor_in_table.attrs.basis, Some(EvaluationBasis::Points));
    assert_eq!(vor_in_table.attrs.entity_id.as_deref(), Some("char-bore-001"));
    assert!(vor_in_table.state.read_only);

    let ak_vor_in = ak_update
        .nodes
        .iter()
        .find(|(_, n)| n.author_id == "viz.results_ac2/row_bore/actual")
        .map(|(_, n)| n)
        .expect("ak vor in table");
    assert_eq!(ak_vor_in.role, AccessKitRole::Cell);
    assert_eq!(ak_vor_in.role_description.as_deref(), Some("value_of_record"));
    assert_ne!(ak_vor_in.flags & (1 << 8), 0, "FLAG_READ_ONLY must be set on ValueOfRecord");

    let ak_vor_out = ak_update
        .nodes
        .iter()
        .find(|(_, n)| n.author_id == "viz.inspector_ac2/measured_outside")
        .map(|(_, n)| n)
        .expect("ak vor outside table");
    assert_eq!(ak_vor_out.role, AccessKitRole::Label, "ValueOfRecord outside Table must map to Label, not Cell");
    assert_eq!(ak_vor_out.role_description.as_deref(), Some("value_of_record"));
    assert_ne!(ak_vor_out.flags & (1 << 8), 0, "FLAG_READ_ONLY must be set");

    // CataloguedState & Explanation (REQ-005, REQ-006).
    let prob = insp.get_str("viz.results_ac2/prob_unc").expect("catalogued_state");
    assert_eq!(prob.role, AxRole::CataloguedState);
    assert_eq!(prob.attrs.reason_code.as_deref(), Some("unc.u_missing"));

    let expl = insp.get_str("viz.results_ac2/why_rule").expect("explanation");
    assert_eq!(expl.role, AxRole::Explanation);
    let sref = expl.attrs.standards_ref.as_ref().expect("standards_ref");
    assert_eq!(sref.designator(), "ISO 14253-1");
    assert_eq!(sref.edition(), "2017");
    assert_eq!(sref.clause(), "5.2");
    assert_eq!(expl.attrs.message_id.as_ref().map(MessageId::as_str), Some("why.rule.iso14253"));

    // C6 bidi sanitization in both projections.
    let chip = insp.get_str("viz.results_ac2/chip_nc").expect("status_chip");
    assert_eq!(chip.role, AxRole::StatusChip);
    assert!(chip.name.contains("\\u{202e}"), "C6 bidi char must be visibly escaped: {}", chip.name);
    assert!(!chip.name.contains('\u{202E}'));

    // Secret redaction in inspection AND PasswordInput + omitted value in AccessKit.
    let sec = insp.get_str("viz.inspector_ac2/api_key").expect("secret field");
    assert!(sec.attrs.secret);
    assert_eq!(sec.value.as_deref(), Some(REDACTED_VALUE));
    assert!(!insp_json.contains("s3cr3t-live-key-9876"), "secret must never leak into redacted inspection JSON");
    assert!(!ak_json.contains("s3cr3t-live-key-9876"), "secret must never leak into AccessKit JSON");
    let ak_sec = ak_update
        .nodes
        .iter()
        .find(|(_, n)| n.author_id == "viz.inspector_ac2/api_key")
        .map(|(_, n)| n)
        .expect("ak secret");
    assert_eq!(ak_sec.role, AccessKitRole::PasswordInput);
    assert_eq!(ak_sec.value, None);

    // `@` preservation for CommandId widget keys (VIZ.SHELL.PALETTE.FORMS).
    let tol = insp.get_str("viz.inspector_ac2/align.run_bestfit@1/tolerance").expect("@-preserving key");
    assert_eq!(tol.value.as_deref(), Some("0.0500"));
    assert_eq!(tol.role, AxRole::TextField);

    // Subtree projection (`VIZ.SHELL.A11Y.UIHOST`).
    let sub_root = WidgetId::parse("viz.results_ac2/char_pos_b").unwrap();
    let sub = tree.to_inspection_subtree(&sub_root, InspectionOptions::default()).unwrap();
    assert_eq!(sub.widget_ids(), vec!["viz.results_ac2/char_pos_b", "viz.results_ac2/char_pos_b/why"]);

    // Platform projection must NEVER leak unrepresentable inspection keys into AccessKit `properties`.
    let parsed_ak = parse(ak_json.as_bytes()).expect("parse AccessKit JSON");
    let CValue::Obj(ak_root) = parsed_ak else { panic!("root obj") };
    let Some(CValue::Arr(nodes)) = ak_root.get("nodes") else { panic!("nodes arr") };
    for pair in nodes {
        let CValue::Arr(items) = pair else { panic!("pair") };
        let CValue::Obj(nobj) = &items[1] else { panic!("node obj") };
        let Some(CValue::Obj(props)) = nobj.get("properties") else { panic!("props obj") };
        for forbidden in ["standards_ref", "basis", "message_id", "secret", "command", "reason_code", "entity_id"] {
            assert!(
                !props.contains_key(forbidden),
                "platform-unrepresentable attr {forbidden:?} leaked into AccessKit properties"
            );
        }
    }

    // StandardsRef anti-prose guard (`CONSTITUTION §5`) and ReasonCode validation.
    assert!(StandardsRef::new("ISO 14253-1 requires conformance zones to be reduced", "2017", "5.2").is_err());
    assert!(ReasonCode::parse("not a reason code").is_err());
    assert!(ReasonCode::parse("decide.rule.missing").is_err());
}

// ------------------------------------------------------------------ AC-3: Duplicate-ID Detection, #dup<n>, Container Rebinding

#[test]
fn ac3_duplicate_key_ok_triple_collision_preexisting_dup_and_container_rebinding() {
    let mut host = DockHost::new(1);
    let dup_pid = PanelId::parse("viz.dup_panel").unwrap();
    host.register(PanelDecl {
        id: dup_pid.clone(),
        owning_crate: "fid-shell".to_string(),
        title: MessageId::parse("panel.viz.dup.title").unwrap(),
        default_area: DockArea::Center,
        is_viewport: true,
        redact_in_capture: false,
        render: Box::new(|ui| {
            use fid_shell::UntrustedText;
            ui.heading("title", UntrustedText::from_content("Dup Test"), None);
            // AC-3: two (and three) widgets with key `ok`.
            ui.button("ok", UntrustedText::from_content("OK First"), CommandId::parse("view.fit@1").ok(), "enabled");
            ui.button("ok", UntrustedText::from_content("OK Second"), CommandId::parse("view.fit@1").ok(), "enabled");
            ui.button("ok", UntrustedText::from_content("OK Third"), CommandId::parse("view.fit@1").ok(), "enabled");
            // Duplicated container with child: child must attach to `.../group#dup1`!
            ui.table("grp", UntrustedText::from_content("Group 1"), "1 row", |t| {
                t.row_header("item", UntrustedText::from_content("Row A"), "row 1");
            });
            ui.table("grp", UntrustedText::from_content("Group 2"), "1 row", |t| {
                t.row_header("item", UntrustedText::from_content("Row B"), "row 1");
            });
        }),
    })
    .unwrap();

    let tree = host.build_ax_tree(PanelScaleContext::default(), None).expect("build tree with dups");
    assert!(tree.has_duplicates());
    let err = tree.assert_no_duplicates().expect_err("CI gate must fail on DuplicateWidgetId");
    assert_eq!(err.code(), "DuplicateWidgetId");

    let ids = tree.widget_ids();
    assert!(ids.contains(&"viz.dup_panel/ok".to_string()));
    assert!(ids.contains(&"viz.dup_panel/ok#dup1".to_string()));
    assert!(ids.contains(&"viz.dup_panel/ok#dup2".to_string()));
    assert!(ids.contains(&"viz.dup_panel/grp".to_string()));
    assert!(ids.contains(&"viz.dup_panel/grp#dup1".to_string()));
    assert!(ids.contains(&"viz.dup_panel/item".to_string()));
    assert!(ids.contains(&"viz.dup_panel/item#dup1".to_string()));

    // Verify duplicated container rebinds child parent_id structurally!
    let child2 = tree.get_str("viz.dup_panel/item#dup1").expect("rebound child");
    assert_eq!(child2.parent_id.as_ref().map(WidgetId::as_str), Some("viz.dup_panel/grp#dup1"));
    let container2 = tree.get_str("viz.dup_panel/grp#dup1").expect("dup container");
    assert_eq!(container2.children, vec![WidgetId::parse_allowing_dup("viz.dup_panel/item#dup1").unwrap()]);

    let dup_diags = tree.duplicate_diagnostics();
    assert_eq!(dup_diags.len(), 4);
    assert!(dup_diags.iter().any(|d| matches!(
        d,
        AxDiagnostic::DuplicateWidgetId { original, assigned, occurrence: 1, .. }
            if original == "viz.dup_panel/ok" && assigned.as_str() == "viz.dup_panel/ok#dup1"
    )));

    // Pre-existing `#dup1` skip: `ok`, `ok#dup1`, `ok` -> third gets `#dup2` (zero collisions).
    let mut b = AxTreeBuilder::new("Shell", AxBounds::from_sanitized(0.0, 0.0, 640.0, 480.0));
    let root = b.root_id().clone();
    let p = b.add_node(&root, AxNodeSpec::new("viz.skip", AxRole::Panel, "Skip Panel")).unwrap();
    let id1 = b.add_node(&p, AxNodeSpec::new("viz.skip/ok", AxRole::Button, "One")).unwrap();
    let id_pre = b.add_node_allowing_dup(&p, AxNodeSpec::new("viz.skip/ok#dup1", AxRole::Button, "Pre")).unwrap();
    let id3 = b.add_node(&p, AxNodeSpec::new("viz.skip/ok", AxRole::Button, "Three")).unwrap();
    assert_eq!(id1.as_str(), "viz.skip/ok");
    assert_eq!(id_pre.as_str(), "viz.skip/ok#dup1");
    assert_eq!(id3.as_str(), "viz.skip/ok#dup2");
    let skip_tree = b.finish(None, None).unwrap();
    skip_tree.verify_projection_parity().unwrap();
    let unique: BTreeSet<String> = skip_tree.widget_ids().into_iter().collect();
    assert_eq!(unique.len(), skip_tree.len());
}

// ------------------------------------------------------------------ AC-4 & AC-5: Platform Adapters, Focus Sync, Diff

#[test]
fn ac4_and_ac5_platform_adapters_incremental_diff_focus_sync_and_projection_parity() {
    let mut host = DockHost::new(1);
    host.register_demo_panels().unwrap();
    host.set_menu_bar(vec![MenuEntry {
        id: "file_save".to_string(),
        title: MessageId::parse("menu.file.save").unwrap(),
        command: CommandId::parse("project.save@1").unwrap(),
    }]);
    host.open_dialog(DialogSpec {
        id: "confirm".to_string(),
        title: MessageId::parse("dialog.confirm.title").unwrap(),
        modal: true,
    });

    let t1 = host.build_ax_tree(PanelScaleContext::default(), None).unwrap();
    t1.assert_no_duplicates().unwrap();
    t1.verify_projection_parity().unwrap();
    assert_eq!(t1.root_id().as_str(), SHELL_WINDOW_ID);

    let insp1 = t1.to_inspection_tree(InspectionOptions::default());
    let ak1 = t1.to_accesskit_update();
    assert_eq!(ak1.tree_id, ACCESSKIT_ROOT_TREE_ID);

    // Every AxNodeId is strictly in 1..=MAX_SAFE_NODE_ID and authorId set == inspection ID set (AC-5).
    for (nid, node) in &ak1.nodes {
        assert!(nid.as_u64() >= 1 && nid.as_u64() <= MAX_SAFE_NODE_ID);
        assert!(!node.label.trim().is_empty(), "AC-4: empty label on {}", node.author_id);
    }
    let insp_set: BTreeSet<String> = insp1.widget_ids().into_iter().collect();
    assert_eq!(insp_set, ak1.author_id_set(), "AC-5: node sets of both projections must be equal by ID");

    // Push through HeadlessPlatformAdapter for BOTH Windows UIA and macOS NSAccessibility (AC-4).
    for target in [PlatformTarget::WindowsUia, PlatformTarget::MacOsNsAccessibility] {
        let mut adapter = HeadlessPlatformAdapter::new(target);
        assert_eq!(adapter.target(), target);
        adapter.push_update(ak1.clone()).expect("initial full AccessKitTreeUpdate passes AC-4");
        assert_eq!(adapter.live_author_ids(), insp_set);
        assert_eq!(adapter.focus(), Some(t1.focus_accesskit_id()));

        // Close dialog + cycle focus via AxFocusTracker -> incremental AxTree::diff update.
        let mut tracker = AxFocusTracker::default();
        let next_focus = tracker.tab_next(&t1).expect("tab next");
        let _ = tracker.tab_next(&t1);
        let resolved = tracker.resolve_focus(&t1, host.focused());
        assert_ne!(resolved, next_focus);

        let mut host2 = DockHost::new(2);
        host2.register_demo_panels().unwrap();
        host2.set_menu_bar(vec![MenuEntry {
            id: "file_save".to_string(),
            title: MessageId::parse("menu.file.save").unwrap(),
            command: CommandId::parse("project.save@1").unwrap(),
        }]);
        let t2 = host2.build_ax_tree(PanelScaleContext::default(), Some(&resolved)).unwrap();
        let diff = AxTree::diff(&t1, &t2);
        assert!(diff.removed.iter().any(|id| id.as_str() == "shell.dialog/confirm"));
        assert!(!diff.root_changed);

        let inc = diff.to_accesskit_update(&t2);
        assert!(inc.tree.is_none());
        adapter.push_update(inc).expect("incremental diff update passes AC-4");
        let insp2_set: BTreeSet<String> = t2.widget_ids().into_iter().collect();
        assert_eq!(adapter.live_author_ids(), insp2_set);
        assert_eq!(adapter.focus(), Some(t2.focus_accesskit_id()));
    }

    // Falsifiability of AC-4: empty accessible name is truthfully preserved (NOT fabricated)
    // and rejected by HeadlessPlatformAdapter!
    let mut bad_builder = AxTreeBuilder::new("Shell", AxBounds::ZERO);
    let root = bad_builder.root_id().clone();
    let _ = bad_builder.add_node(&root, AxNodeSpec::new("viz.broken/unnamed", AxRole::Button, "   ")).unwrap();
    let bad_tree = bad_builder.finish(None, None).unwrap();
    assert!(bad_tree.diagnostics().iter().any(|d| matches!(d, AxDiagnostic::EmptyAccessibleName { .. })));
    assert_eq!(bad_tree.get_str("viz.broken/unnamed").unwrap().name, "   ");
    let mut strict_adapter = HeadlessPlatformAdapter::new(PlatformTarget::WindowsUia);
    let err = strict_adapter.push_update(bad_tree.to_accesskit_update()).expect_err("AC-4 must reject blank name");
    assert!(matches!(err, AxTreeError::EmptyAccessibleName { .. }));
}

// ------------------------------------------------------------------ Real Out-of-Process `fid-northstar audit-ui` + Falsifiability

#[test]
fn ac4_and_ac5_out_of_process_fid_northstar_audit_ui_both_formats_and_falsifiability() {
    let root = repo_root();
    let tmp = TempDirGuard::new("audit-ui-dual");
    let canon_dir = tmp.path().join("canonical");
    let ak_dir_1 = tmp.path().join("accesskit-1");
    let ak_dir_2 = tmp.path().join("accesskit-2");

    let matrix_scales = [UiScale::PCT_75, UiScale::PCT_100, UiScale::PCT_150, UiScale::PCT_200];
    assert_eq!(MATRIX_SCALES_PCT, [75, 100, 150, 200]);

    // 1. Canonical format export + real fid-northstar audit-ui --require-matrix --json.
    let s_canon = export_audit_matrix_with_a11y_format(
        &root,
        &canon_dir,
        &matrix_scales,
        OsScaleFactor::ONE,
        A11yExportFormat::Canonical,
    )
    .expect("export canonical 4x4 matrix");
    assert_eq!(s_canon.frames_exported, 16);

    let (code_c, out_c, err_c) = run_audit_ui(&canon_dir, true);
    assert_eq!(code_c, Some(0), "canonical audit-ui failed:\nstdout:\n{out_c}\nstderr:\n{err_c}");
    let CValue::Obj(rep_c) = parse(out_c.as_bytes()).unwrap() else { panic!("json obj") };
    assert_eq!(rep_c.get("passed"), Some(&CValue::Bool(true)));
    assert_eq!(rep_c.get("matrix_complete"), Some(&CValue::Bool(true)));
    assert_eq!(rep_c.get("a11y_format"), Some(&CValue::Str("canonical".to_string())));
    assert_eq!(rep_c.get("a11y_completeness_pct"), Some(&CValue::Num(100.0)));
    assert_eq!(rep_c.get("findings"), Some(&CValue::Arr(Vec::new())));

    // 2. AccessKitTreeUpdate format export (x2 byte-identical) + real fid-northstar audit-ui --require-matrix --json.
    let s_ak1 = export_audit_matrix_with_a11y_format(
        &root,
        &ak_dir_1,
        &matrix_scales,
        OsScaleFactor::ONE,
        A11yExportFormat::AccessKitTreeUpdate,
    )
    .expect("export AccessKitTreeUpdate 4x4 matrix #1");
    let s_ak2 = export_audit_matrix_with_a11y_format(
        &root,
        &ak_dir_2,
        &matrix_scales,
        OsScaleFactor::ONE,
        A11yExportFormat::AccessKitTreeUpdate,
    )
    .expect("export AccessKitTreeUpdate 4x4 matrix #2");
    assert_eq!(s_ak1.manifest_digest, s_ak2.manifest_digest);

    let mut f1 = BTreeMap::new();
    let mut f2 = BTreeMap::new();
    collect_relative_files(&ak_dir_1, &ak_dir_1, &mut f1);
    collect_relative_files(&ak_dir_2, &ak_dir_2, &mut f2);
    assert_eq!(f1, f2, "AccessKitTreeUpdate 4x4 export must be 100% byte-identical across runs");

    let (code_ak, out_ak, err_ak) = run_audit_ui(&ak_dir_1, true);
    assert_eq!(code_ak, Some(0), "AccessKitTreeUpdate audit-ui failed:\nstdout:\n{out_ak}\nstderr:\n{err_ak}");
    let CValue::Obj(rep_ak) = parse(out_ak.as_bytes()).unwrap() else { panic!("json obj") };
    assert_eq!(rep_ak.get("passed"), Some(&CValue::Bool(true)));
    assert_eq!(rep_ak.get("matrix_complete"), Some(&CValue::Bool(true)));
    assert_eq!(rep_ak.get("a11y_format"), Some(&CValue::Str("accesskit-tree-update".to_string())));
    assert_eq!(rep_ak.get("a11y_completeness_pct"), Some(&CValue::Num(100.0)));
    assert_eq!(rep_ak.get("findings"), Some(&CValue::Arr(Vec::new())));

    // 3. Negative Falsifiability Controls on AccessKitTreeUpdate JSON (using light-100.json).
    let sample_a11y_rel = "a11y/light-100.json";
    let clean_ak_bytes = fs::read(ak_dir_1.join(sample_a11y_rel)).unwrap();

    // Helper: clone ak_dir_1 into a scratch dir, mutate a11y/light-100.json, run audit-ui, assert exit 1 + finding code.
    let assert_mutation_caught = |tag: &str, expected_code: &str, mutate: &dyn Fn(&mut CValue)| {
        let mut_dir = tmp.path().join(format!("neg-{tag}"));
        copy_dir_recursive(&ak_dir_1, &mut_dir);
        let mut parsed = parse(&clean_ak_bytes).unwrap();
        mutate(&mut parsed);
        fs::write(mut_dir.join(sample_a11y_rel), to_canonical_bytes(&parsed).unwrap()).unwrap();
        let (code, stdout, stderr) = run_audit_ui(&mut_dir, true);
        assert_eq!(
            code,
            Some(1),
            "negative control {tag} should exit 1 with {expected_code}; got {code:?}\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        assert!(stdout.contains(expected_code), "negative control {tag} missing {expected_code} in stdout:\n{stdout}");
    };

    // Neg (a): Strip ACTION_FOCUS from TreeItem `viz.tree/datum_a` -> NS-A11Y-NO-KB.
    assert_mutation_caught("strip-focus", "NS-A11Y-NO-KB", &|val| {
        if let CValue::Obj(root_obj) = val {
            if let Some(CValue::Arr(nodes)) = root_obj.get_mut("nodes") {
                for entry in nodes.iter_mut() {
                    if let CValue::Arr(pair) = entry {
                        if let CValue::Obj(nobj) = &mut pair[1] {
                            let is_target = nobj
                                .get("properties")
                                .and_then(|p| match p {
                                    CValue::Obj(po) => po.get("authorId"),
                                    _ => None,
                                })
                                .is_some_and(|v| v == &CValue::Str("viz.tree/datum_a".to_string()));
                            if is_target {
                                nobj.insert("actions".to_string(), CValue::Num(1.0));
                                // Click only, no Focus!
                            }
                        }
                    }
                }
            }
        }
    });

    // Neg (b): Blank `label` on Table `viz.results/characteristics` -> NS-A11Y-NO-NAME.
    assert_mutation_caught("blank-table-name", "NS-A11Y-NO-NAME", &|val| {
        if let CValue::Obj(root_obj) = val {
            if let Some(CValue::Arr(nodes)) = root_obj.get_mut("nodes") {
                for entry in nodes.iter_mut() {
                    if let CValue::Arr(pair) = entry {
                        if let CValue::Obj(nobj) = &mut pair[1] {
                            if let Some(CValue::Obj(po)) = nobj.get_mut("properties") {
                                if po.get("authorId") == Some(&CValue::Str("viz.results/characteristics".to_string())) {
                                    po.insert("label".to_string(), CValue::Str(String::new()));
                                }
                            }
                        }
                    }
                }
            }
        }
    });

    // Neg (c): Move TreeItem `viz.tree/datum_a` out of Tree directly under Window -> NS-A11Y-ORPHAN-TREEITEM.
    assert_mutation_caught("orphan-treeitem", "NS-A11Y-ORPHAN-TREEITEM", &|val| {
        let mut item_id: Option<CValue> = None;
        if let CValue::Obj(root_obj) = val {
            if let Some(CValue::Arr(nodes)) = root_obj.get_mut("nodes") {
                for entry in nodes.iter() {
                    if let CValue::Arr(pair) = entry {
                        if let CValue::Obj(nobj) = &pair[1] {
                            if let Some(CValue::Obj(po)) = nobj.get("properties") {
                                if po.get("authorId") == Some(&CValue::Str("viz.tree/datum_a".to_string())) {
                                    item_id = Some(pair[0].clone());
                                }
                            }
                        }
                    }
                }
                let target_id = item_id.expect("find datum_a id");
                for entry in nodes.iter_mut() {
                    if let CValue::Arr(pair) = entry {
                        if let CValue::Obj(nobj) = &mut pair[1] {
                            if let Some(CValue::Obj(po)) = nobj.get_mut("properties") {
                                if po.get("authorId") == Some(&CValue::Str("viz.tree/elements".to_string())) {
                                    if let Some(CValue::Arr(ch)) = po.get_mut("children") {
                                        ch.retain(|c| c != &target_id);
                                    }
                                }
                                if po.get("authorId") == Some(&CValue::Str("shell.window".to_string())) {
                                    if let Some(CValue::Arr(ch)) = po.get_mut("children") {
                                        ch.push(target_id.clone());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    });

    // Neg (d): Force a non-table node (`viz.viewport/hud_drf`) to role `"cell"` -> NS-A11Y-ORPHAN-TABLECELL.
    assert_mutation_caught("orphan-tablecell", "NS-A11Y-ORPHAN-TABLECELL", &|val| {
        if let CValue::Obj(root_obj) = val {
            if let Some(CValue::Arr(nodes)) = root_obj.get_mut("nodes") {
                for entry in nodes.iter_mut() {
                    if let CValue::Arr(pair) = entry {
                        if let CValue::Obj(nobj) = &mut pair[1] {
                            let is_hud = nobj
                                .get("properties")
                                .and_then(|p| match p {
                                    CValue::Obj(po) => po.get("authorId"),
                                    _ => None,
                                })
                                .is_some_and(|v| v == &CValue::Str("viz.viewport/hud_drf".to_string()));
                            if is_hud {
                                nobj.insert("role".to_string(), CValue::Str("cell".to_string()));
                            }
                        }
                    }
                }
            }
        }
    });

    // 4. Real out-of-process `fid-northstar audit-ui --json` on a metrology-rich AccessKitTreeUpdate
    // containing ALL 5 metrology roles (ValueOfRecord inside AND outside Table, NotDecidable,
    // CataloguedState, Explanation, StatusChip) + TextField(secret=true) -> 0 findings, 100.0%!
    {
        let mut mhost = DockHost::new(99);
        mhost.register_demo_panels().unwrap();
        let m_pid = PanelId::parse("viz.metrology_audit").unwrap();
        mhost
            .register(PanelDecl {
                id: m_pid,
                owning_crate: "fid-shell".to_string(),
                title: MessageId::parse("panel.viz.metrology.title").unwrap(),
                default_area: DockArea::Right,
                is_viewport: false,
                redact_in_capture: false,
                render: Box::new(|ui| {
                    use fid_shell::{KernelFormattedValue, UntrustedText};
                    ui.heading("title", UntrustedText::from_content("Metrology Audit Panel"), None);
                    // ValueOfRecord OUTSIDE Table -> maps to Label (0 NS-A11Y-ORPHAN-TABLECELL!).
                    ui.ax_value_of_record(
                        "outside_vor",
                        UntrustedText::from_content("Summary Bore"),
                        KernelFormattedValue::from_kernel_string("12.0000").unwrap(),
                        EvaluationBasis::Points,
                        "char-bore-1",
                        None,
                    );
                    ui.ax_not_decidable(
                        "nd_row",
                        UntrustedText::from_content("Position B — NOT_DECIDABLE"),
                        ReasonCode::parse("decide.rule_missing").unwrap(),
                        EvaluationBasis::ResultsOnly,
                        "char-pos-b",
                        None,
                        |r| {
                            r.ax_action(
                                "why",
                                UntrustedText::from_content("Why?"),
                                CommandId::parse("explain.result@1").unwrap(),
                                "enabled",
                            );
                        },
                    );
                    ui.ax_catalogued_state(
                        "cat_state",
                        UntrustedText::from_content("Uncertainty missing"),
                        ReasonCode::parse("unc.u_missing").unwrap(),
                        Some("char-bore-1"),
                        None,
                        |p| {
                            p.ax_action(
                                "fix",
                                UntrustedText::from_content("Propagate"),
                                CommandId::parse("unc.propagate_auto@1").unwrap(),
                                "enabled",
                            );
                        },
                    );
                    ui.ax_explanation(
                        "expl",
                        UntrustedText::from_content("Decision rule reference"),
                        StandardsRef::new("ISO 14253-1", "2017", "5.2").unwrap(),
                        MessageId::parse("why.iso14253.cl52").unwrap(),
                        Some("char-pos-b"),
                    );
                    ui.ax_status_chip(
                        "chip",
                        "[OK]",
                        UntrustedText::from_content("CONFORMS"),
                        UiStyleToken::StatusConforms,
                        UiStyleToken::SurfaceRaised,
                        None,
                        None,
                    );
                    ui.ax_text_field(
                        "secret_tok",
                        UntrustedText::from_content("Secret Token"),
                        "must-not-appear",
                        true,
                        false,
                        None,
                    );
                }),
            })
            .unwrap();

        let mtree = mhost.build_ax_tree(PanelScaleContext::default(), None).unwrap();
        mtree.assert_no_duplicates().unwrap();
        mtree.verify_projection_parity().unwrap();

        let met_dir = tmp.path().join("metrology-ak");
        copy_dir_recursive(&ak_dir_1, &met_dir);
        let met_ak_bytes = to_canonical_bytes(&mtree.to_accesskit_tree_update_cvalue()).unwrap();
        assert!(!String::from_utf8_lossy(&met_ak_bytes).contains("must-not-appear"));
        fs::write(met_dir.join(sample_a11y_rel), &met_ak_bytes).unwrap();

        let (mcode, mout, merr) = run_audit_ui(&met_dir, true);
        assert_eq!(mcode, Some(0), "metrology AccessKitTreeUpdate audit-ui failed:\nstdout:\n{mout}\nstderr:\n{merr}");
        let CValue::Obj(mrep) = parse(mout.as_bytes()).unwrap() else { panic!("json obj") };
        assert_eq!(mrep.get("passed"), Some(&CValue::Bool(true)));
        assert_eq!(mrep.get("a11y_format"), Some(&CValue::Str("accesskit-tree-update".to_string())));
        assert_eq!(mrep.get("a11y_completeness_pct"), Some(&CValue::Num(100.0)));
        assert_eq!(mrep.get("findings"), Some(&CValue::Arr(Vec::new())));
    }
}

// ------------------------------------------------------------------ Performance Budget (`10^4` nodes < 3 ms on H1)

#[test]
fn perf_10k_nodes_build_and_dual_projection() {
    let mut tree_specs = Vec::with_capacity(5_000);
    for i in 0..5_000usize {
        let mut s = AxNodeSpec::new(format!("viz.tree/e_{i}"), AxRole::TreeItem, format!("Element {i}"));
        s.state.interactive = true;
        s.state.keyboard_focusable = true;
        s.state.selected = Some(i == 0);
        s.bounds = AxBounds::from_sanitized(10.0, (i as f64) * 24.0, 240.0, 24.0);
        tree_specs.push(s);
    }
    let mut cell_specs = Vec::with_capacity(4_995);
    for i in 0..4_995usize {
        let mut s = AxNodeSpec::new(format!("viz.results/c_{i}"), AxRole::ValueOfRecord, format!("Characteristic {i}"));
        s.value = Some("12.0000".to_string());
        s.attrs.basis = Some(EvaluationBasis::Points);
        s.attrs.position =
            Some(AxPositionMeta { row_index: Some(i as u32), column_index: Some(1), ..Default::default() });
        s.bounds = AxBounds::from_sanitized(300.0, (i as f64) * 24.0, 160.0, 24.0);
        cell_specs.push(s);
    }

    let run_once = |t_specs: Vec<AxNodeSpec>, c_specs: Vec<AxNodeSpec>| -> (AxTree, f64, f64, f64) {
        let start_build = Instant::now();
        let mut b = AxTreeBuilder::with_capacity(
            "Metrology Maven Shell",
            AxBounds::from_sanitized(0.0, 0.0, 1920.0, 1080.0),
            10_000,
        );
        let root = b.root_id().clone();
        let p_tree = b.add_node(&root, AxNodeSpec::new("viz.tree", AxRole::Panel, "Elements")).unwrap();
        let tree_c = b.add_node(&p_tree, AxNodeSpec::new("viz.tree/elements", AxRole::Tree, "Elements Tree")).unwrap();
        for s in t_specs {
            let _ = b.add_node(&tree_c, s).unwrap();
        }
        let p_res = b.add_node(&root, AxNodeSpec::new("viz.results", AxRole::Panel, "Results")).unwrap();
        let tbl_c =
            b.add_node(&p_res, AxNodeSpec::new("viz.results/characteristics", AxRole::Table, "Results")).unwrap();
        for s in c_specs {
            let _ = b.add_node(&tbl_c, s).unwrap();
        }
        let tree = b.finish(None, None).unwrap();
        let build_ms = start_build.elapsed().as_secs_f64() * 1_000.0;

        let start_insp = Instant::now();
        let insp = tree.to_inspection_tree(InspectionOptions::default());
        let insp_ms = start_insp.elapsed().as_secs_f64() * 1_000.0;

        let start_ak = Instant::now();
        let ak = tree.to_accesskit_update();
        let ak_ms = start_ak.elapsed().as_secs_f64() * 1_000.0;

        assert_eq!(insp.nodes.len(), 10_000);
        assert_eq!(ak.nodes.len(), 10_000);
        (tree, build_ms, insp_ms, ak_ms)
    };

    let (tree, warm_build_ms, warm_insp_ms, warm_ak_ms) = run_once(tree_specs.clone(), cell_specs.clone());
    assert_eq!(tree.len(), 10_000);
    tree.assert_no_duplicates().unwrap();
    tree.verify_projection_parity().unwrap();

    let (build_ms, insp_ms, ak_ms) = if cfg!(debug_assertions) {
        (warm_build_ms, warm_insp_ms, warm_ak_ms)
    } else {
        let mut builds = Vec::with_capacity(5);
        let mut insps = Vec::with_capacity(5);
        let mut aks = Vec::with_capacity(5);
        for _ in 0..5 {
            let (_t, bm, im, am) = run_once(tree_specs.clone(), cell_specs.clone());
            builds.push(bm);
            insps.push(im);
            aks.push(am);
        }
        builds.sort_by(f64::total_cmp);
        insps.sort_by(f64::total_cmp);
        aks.sort_by(f64::total_cmp);
        (builds[2], insps[2], aks[2])
    };

    println!(
        "VIZ.SHELL.A11Y.AXTREE 10,000-node timing (median): build={build_ms:.3} ms, inspection={insp_ms:.3} ms, accesskit={ak_ms:.3} ms"
    );

    let build_limit_ms = if cfg!(debug_assertions) { 1_000.0 } else { 50.0 };
    assert!(build_ms < build_limit_ms, "10,000-node AxTree build took {build_ms:.3} ms (limit {build_limit_ms:.1} ms)");
}
