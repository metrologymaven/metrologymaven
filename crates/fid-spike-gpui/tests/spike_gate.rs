//! End-to-end automated gate tests for `VIZ.SHELL.SPKGPUI` (`AC-1`..`AC-5`).

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_spike_gpui::export::export_audit_matrix;
use fid_spike_gpui::gpui_view::{
    table_action_to_keystrokes, tree_action_to_keystrokes, verify_tree_update_roles, workspace_geometry,
    SpikeWorkspaceView,
};
use fid_spike_gpui::headless_platform::SpikeHarness;
use fid_spike_gpui::panel::PanelUi;
use fid_spike_gpui::table100k::{load_table_keyboard, verify_table_fixtures, CharTable, EXACT_DECIMAL_TEXT};
use fid_spike_gpui::theme::{ThemeId, TokenBundle};
use fid_spike_gpui::tree10k::{load_tree_keyboard, ElementTree, TreeAction};
use fid_spike_gpui::viewport::{
    sample_scene_digest, CameraState, ExternalViewportSurface, FidRenderViewport, ViewportKey,
};
use fid_spike_gpui::GpuiSpikeError;
use gpui::AppContext as _;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Instant, SystemTime};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("workspace root").to_path_buf()
}

fn temp_target_dir(name: &str) -> PathBuf {
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let dir = base.join(format!("{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp artifact dir");
    dir
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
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

fn is_northstar_fresh(bin: &Path, root: &Path) -> bool {
    let Ok(bin_mtime) = fs::metadata(bin).and_then(|m| m.modified()) else {
        return false;
    };
    let ns_dir = root.join("crates/fid-northstar");
    let cargo_mtime = max_mtime_in_tree(&ns_dir.join("Cargo.toml"));
    let src_mtime = max_mtime_in_tree(&ns_dir.join("src"));
    let latest_src = match (cargo_mtime, src_mtime) {
        (Some(a), Some(b)) => a.max(b),
        (Some(a), None) | (None, Some(a)) => a,
        (None, None) => return true,
    };
    bin_mtime >= latest_src
}

fn resolve_fid_northstar_bin() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let exe_suffix = std::env::consts::EXE_SUFFIX;
        let root = repo_root();

        // 1. Explicit override via FID_NORTHSTAR_BIN
        if let Some(override_path) = std::env::var_os("FID_NORTHSTAR_BIN") {
            let p = PathBuf::from(override_path);
            if p.is_file() {
                return p;
            }
        }

        // 2. Fast zero-lock sibling binary in current Cargo profile dir (if fresh)
        if let Ok(cur_exe) = std::env::current_exe() {
            if let Some(profile_dir) = cur_exe.parent().and_then(Path::parent) {
                let candidate = profile_dir.join(format!("fid-northstar{exe_suffix}"));
                if candidate.is_file() && is_northstar_fresh(&candidate, &root) {
                    return candidate;
                }
            }
        }

        // 3. Deadlock-free isolated build under CARGO_TARGET_TMPDIR/fid-northstar-build
        let isolated_target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("fid-northstar-build");
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let status = Command::new(cargo)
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
            .status()
            .expect("spawn isolated cargo build for fid-northstar");
        assert!(status.success(), "isolated cargo build -p fid-northstar failed with {status}");
        let built = isolated_target.join("debug").join(format!("fid-northstar{exe_suffix}"));
        assert!(built.is_file(), "expected built fid-northstar binary at {}", built.display());
        built
    })
}

fn percentile_ms(samples_us: &mut [u128], pct: f64) -> f64 {
    if samples_us.is_empty() {
        return 0.0;
    }
    samples_us.sort_unstable();
    let idx = (((samples_us.len() - 1) as f64) * pct).round() as usize;
    samples_us[idx.min(samples_us.len() - 1)] as f64 / 1000.0
}

#[test]
fn ac1_viewport_dirty_cache_and_zero_readbacks() {
    let root = repo_root();
    let bundle = TokenBundle::load_from_dir(&root.join("design/tokens")).expect("load tokens");
    let tokens = bundle.theme(ThemeId::Light).expect("light").clone();
    let geom = workspace_geometry(&tokens, 100);
    let tree = ElementTree::load_file(&root.join("fixtures/viz/tree-10k/tree.tsv")).expect("tree");
    let table = CharTable::fixture().expect("table");
    let policy_path = root.join("platform/gpu-policy.toml");
    let viewport = FidRenderViewport::new_headless(Some(&policy_path)).expect("probe viewport");
    let probe = viewport.probe_outcome().clone();
    eprintln!("[AC-1] fid-render ProbeOutcome: {probe:?}");

    // Verify 0x0 rejection directly on ExternalViewportSurface.
    {
        let mut bad_vp = FidRenderViewport::new_headless(Some(&policy_path)).expect("vp");
        let err = bad_vp.present(
            ViewportKey {
                scene_digest: sample_scene_digest(1),
                camera_hash: CameraState::default().hash(),
                physical_size: (0, 100),
            },
            [0, 0, 0],
        );
        assert!(matches!(err, Err(GpuiSpikeError::SurfaceMismatch(_))));
    }

    let scene0 = sample_scene_digest(1);
    let mut harness =
        SpikeHarness::open(geom.win_w as f32, geom.win_h as f32, 1.0, tokens.surface_base, move |_window, cx| {
            cx.new(|cx| SpikeWorkspaceView::new(tokens, 100, viewport, scene0, tree, table, cx))
        })
        .expect("open GPUI harness");

    // Frame 1 (initial mount): exactly 1 3D pass, 1 target rebuild, 0 readbacks.
    let m0 = harness
        .update_view(|v, _, _| {
            assert_eq!(v.last_viewport_error(), None);
            v.viewport().metrics()
        })
        .expect("read metrics");
    assert_eq!(m0.render_3d_passes, 1);
    assert_eq!(m0.target_rebuilds, 1);
    assert_eq!(m0.interactive_readbacks, 0);

    // 100 UI-only table scroll frames with unchanged camera, scene digest, and viewport size.
    let mut frame_times_us = Vec::with_capacity(100);
    for step in 0..100usize {
        let t0 = Instant::now();
        harness
            .update_view(|v, _, cx| {
                v.scroll_table_to((step * 17) % 100_000, cx);
            })
            .expect("scroll table");
        harness.draw_frame().expect("draw scroll frame");
        frame_times_us.push(t0.elapsed().as_micros());
    }

    let m_after_100 = harness.update_view(|v, _, _| v.viewport().metrics()).expect("metrics after 100 frames");
    assert_eq!(
        m_after_100.render_3d_passes - m0.render_3d_passes,
        0,
        "AC-1 requires 0 delta 3D passes over 100 UI-only scroll frames"
    );
    assert_eq!(m_after_100.ui_only_cache_hits, 100);
    assert_eq!(m_after_100.interactive_readbacks, 0);

    let p50 = percentile_ms(&mut frame_times_us, 0.50);
    let p95 = percentile_ms(&mut frame_times_us, 0.95);
    eprintln!("[AC-1/AC-2] 100 UI-only 100k-table scroll frames: p50={p50:.3} ms, p95={p95:.3} ms");

    // Camera change triggers exactly +1 3D pass, 0 target rebuilds.
    harness
        .update_view(|v, _, cx| {
            let mut cam = CameraState::default();
            cam.eye[0] += 15.0;
            v.set_camera(cam, cx);
        })
        .expect("update camera");
    harness.draw_frame().expect("draw camera frame");
    let m_cam = harness.update_view(|v, _, _| v.viewport().metrics()).expect("m_cam");
    assert_eq!(m_cam.render_3d_passes, 2);
    assert_eq!(m_cam.target_rebuilds, 1);
    assert_eq!(m_cam.interactive_readbacks, 0);

    // Scene digest change triggers +1 3D pass, 0 target rebuilds.
    harness.update_view(|v, _, cx| v.set_scene_digest(sample_scene_digest(2), cx)).expect("update scene");
    harness.draw_frame().expect("draw scene frame");
    let m_scene = harness.update_view(|v, _, _| v.viewport().metrics()).expect("m_scene");
    assert_eq!(m_scene.render_3d_passes, 3);
    assert_eq!(m_scene.target_rebuilds, 1);
    assert_eq!(m_scene.interactive_readbacks, 0);

    // Viewport resize triggers +1 3D pass and +1 target rebuild, still 0 readbacks.
    harness
        .update_view(|v, _, cx| {
            let cur = v.viewport_key().physical_size;
            v.set_viewport_size((cur.0 + 32, cur.1 + 16), cx);
        })
        .expect("resize viewport");
    harness.draw_frame().expect("draw resized frame");
    let m_resize = harness.update_view(|v, _, _| v.viewport().metrics()).expect("m_resize");
    assert_eq!(m_resize.render_3d_passes, 4);
    assert_eq!(m_resize.target_rebuilds, 2);
    assert_eq!(m_resize.interactive_readbacks, 0);
}

#[test]
fn ac2_tree10k_and_table100k_gpui_keyboard_and_exact_decimal() {
    let root = repo_root();
    let bundle = TokenBundle::load_from_dir(&root.join("design/tokens")).expect("load tokens");
    let tokens = bundle.theme(ThemeId::Dark).expect("dark").clone();
    let geom = workspace_geometry(&tokens, 100);

    let tree_dir = root.join("fixtures/viz/tree-10k");
    let table_dir = root.join("fixtures/viz/char-table-100k");

    let tree = ElementTree::load_file(&tree_dir.join("tree.tsv")).expect("load tree-10k");
    assert_eq!(tree.len(), 10_000);

    // Verify CONSTITUTION C6 hostile text escaping on IDs 1197, 7720, 8767.
    for (id, expected_display) in
        [(1197u32, "point\\u{200b}78"), (7720u32, "point 8 \\u{202e}gnp.exe"), (8767u32, "C:\\\\probe\\\\point 778")]
    {
        let item = tree.get(id).expect("hostile item present");
        assert_eq!(item.display(), expected_display);
        assert_eq!(item.rename_seed(), "", "hostile item {id} must have empty rename_seed");
        assert!(!item.display().contains('\u{200b}'));
        assert!(!item.display().contains('\u{202e}'));
    }

    let table = CharTable::fixture().expect("generate 100k table");
    assert_eq!(table.len(), 100_000);
    verify_table_fixtures(&table, &table_dir).expect("verify digest/sample/sort/filter/copy");

    let tree_steps = load_tree_keyboard(&tree_dir.join("keyboard.tsv")).expect("load tree keyboard");
    assert_eq!(tree_steps.len(), 48);
    let table_steps = load_table_keyboard(&table_dir.join("keyboard.tsv")).expect("load table keyboard");
    assert_eq!(table_steps.len(), 95);

    let policy_path = root.join("platform/gpu-policy.toml");
    let viewport = FidRenderViewport::new_headless(Some(&policy_path)).expect("vp");
    let scene0 = sample_scene_digest(7);

    let mut harness =
        SpikeHarness::open(geom.win_w as f32, geom.win_h as f32, 1.0, tokens.surface_base, move |_window, cx| {
            cx.new(|cx| SpikeWorkspaceView::new(tokens, 100, viewport, scene0, tree, table, cx))
        })
        .expect("open harness");

    // 1. Focus tree and drive ALL 48/48 tree-10k keyboard steps through real GPUI dispatch_keystroke.
    harness
        .update_view(|v, window, cx| {
            assert_eq!(v.tree_panel().panel_id(), "element-tree");
            assert_eq!(v.table_panel().panel_id(), "char-table");
            v.focus_tree(window, cx);
        })
        .expect("focus tree");
    harness.draw_frame().expect("draw after tree focus");

    let mut tree_step_times_us = Vec::with_capacity(tree_steps.len());
    for step in &tree_steps {
        let t0 = Instant::now();
        for ks in tree_action_to_keystrokes(&step.action) {
            harness.dispatch_keystroke(ks).expect("dispatch tree keystroke");
        }
        harness.draw_frame().expect("draw tree step");
        tree_step_times_us.push(t0.elapsed().as_micros());

        let (got_focus, got_sel, got_name) = harness
            .update_view(|v, _, _| {
                let focus = v.tree_panel().view.focus();
                let sel: Vec<u32> = v.tree_panel().view.selection().iter().copied().collect();
                let name = focus.and_then(|id| v.tree_panel().tree.get(id)).map(|it| it.raw().to_string());
                (focus, sel, name)
            })
            .expect("inspect tree state");
        assert_eq!(got_focus, step.expected_focus, "tree step {} focus mismatch", step.step);
        assert_eq!(got_sel, step.expected_selection, "tree step {} selection mismatch", step.step);
        assert_eq!(got_name, step.expected_name, "tree step {} focused name mismatch", step.step);
    }

    // Measure 50 expanded 10k-tree scroll frames through real GPUI.
    harness
        .update_view(|v, _, cx| {
            let p = v.tree_panel_mut();
            p.view.apply(&mut p.tree, &TreeAction::Filter(String::new()));
            p.view.apply(&mut p.tree, &TreeAction::ExpandAll);
            assert_eq!(p.visible_count(), 10_000);
            cx.notify();
        })
        .expect("expand all 10k tree");
    let mut tree_scroll_us = Vec::with_capacity(50);
    for i in 0..50usize {
        let t0 = Instant::now();
        harness.update_view(|v, _, cx| v.scroll_tree_to((i * 197) % 10_000, cx)).expect("scroll tree");
        harness.draw_frame().expect("draw tree scroll");
        tree_scroll_us.push(t0.elapsed().as_micros());
    }

    // 2. Focus table and drive ALL 95/95 char-table-100k keyboard steps through real GPUI dispatch_keystroke.
    harness.update_view(|v, window, cx| v.focus_table(window, cx)).expect("focus table");
    harness.draw_frame().expect("draw after table focus");

    let mut saw_exact_decimal_0_0500 = false;
    let mut table_step_times_us = Vec::with_capacity(table_steps.len());
    for step in &table_steps {
        let t0 = Instant::now();
        for ks in table_action_to_keystrokes(&step.action) {
            harness.dispatch_keystroke(ks).expect("dispatch table keystroke");
        }
        harness.draw_frame().expect("draw table step");
        table_step_times_us.push(t0.elapsed().as_micros());

        let got = harness
            .update_view(|v, _, _| v.table_panel().grid.snapshot_state(&v.table_panel().table))
            .expect("snapshot table state");
        assert_eq!(got, step.expect, "table step {} ({:?}) mismatch", step.step, step.action);
        if step.step == 7 {
            // Step 7 commits "0.0500" verbatim into Upper tolerance without binary float round-trip.
            assert_eq!(got[7], EXACT_DECIMAL_TEXT);
            saw_exact_decimal_0_0500 = true;
        }
    }
    assert!(saw_exact_decimal_0_0500, "must verify exact decimal preservation of \"0.0500\"");

    let (tree_rebuilds, tree_ops, table_refreshes, table_ops) = harness
        .update_view(|v, _, _| {
            (
                v.tree_panel().view.rebuilds(),
                v.tree_panel().view.ops_applied(),
                v.table_panel().grid.refreshes(),
                v.table_panel().grid.ops_applied(),
            )
        })
        .expect("read counters");
    eprintln!(
        "[AC-2] tree-10k 48 steps p50={:.3} ms p95={:.3} ms | 10k scroll p50={:.3} ms p95={:.3} ms | rebuilds={tree_rebuilds} ops={tree_ops}",
        percentile_ms(&mut tree_step_times_us, 0.50),
        percentile_ms(&mut tree_step_times_us, 0.95),
        percentile_ms(&mut tree_scroll_us, 0.50),
        percentile_ms(&mut tree_scroll_us, 0.95),
    );
    eprintln!(
        "[AC-2] char-table-100k 95 steps p50={:.3} ms p95={:.3} ms | refreshes={table_refreshes} ops={table_ops}",
        percentile_ms(&mut table_step_times_us, 0.50),
        percentile_ms(&mut table_step_times_us, 0.95),
    );
}

#[test]
fn ac3_headless_accesskit_and_hidpi_scale2_render() {
    let root = repo_root();
    let bundle = TokenBundle::load_from_dir(&root.join("design/tokens")).expect("load tokens");
    let tokens = bundle.theme(ThemeId::Hc).expect("hc").clone();
    let geom = workspace_geometry(&tokens, 100);
    let tree = ElementTree::load_file(&root.join("fixtures/viz/tree-10k/tree.tsv")).expect("tree");
    let table = CharTable::fixture().expect("table");
    let policy_path = root.join("platform/gpu-policy.toml");
    let viewport = FidRenderViewport::new_headless(Some(&policy_path)).expect("vp");
    let scene0 = sample_scene_digest(9);

    let mut harness = SpikeHarness::open(
        geom.win_w as f32,
        geom.win_h as f32,
        2.0, // Dedicated HiDPI 2x scale_factor verification
        tokens.surface_base,
        move |_window, cx| {
            cx.new(|cx| {
                let mut v = SpikeWorkspaceView::new(tokens, 100, viewport, scene0, tree, table, cx);
                let p = v.tree_panel_mut();
                p.view.apply(&mut p.tree, &TreeAction::Right);
                v
            })
        },
    )
    .expect("open HiDPI harness");

    // 1. Live AccessKit TreeUpdate + verbatim debug_a11y_tree_json()
    let update = harness.last_tree_update().expect("AccessKit TreeUpdate captured synchronously on Frame 1");
    verify_tree_update_roles(&update).expect("TreeUpdate exposes all 6 required container roles");

    let debug_json = harness.debug_a11y_tree_json().expect("debug_a11y_tree_json must be Some");
    for required_role in ["\"Tree\"", "\"TreeItem\"", "\"Table\"", "\"RowHeader\"", "\"ColumnHeader\"", "\"Cell\""] {
        assert!(debug_json.contains(required_role), "debug_a11y_tree_json missing {required_role}");
    }

    // 2. Verify genuine 2x HiDPI RGBA8 render dimensions and crisp multi-color rasterization.
    let img = harness.render_to_image().expect("render 2x HiDPI image");
    assert_eq!(img.width(), geom.win_w * 2);
    assert_eq!(img.height(), geom.win_h * 2);
    let distinct: BTreeSet<[u8; 3]> = img.pixels().map(|p| [p.0[0], p.0[1], p.0[2]]).collect();
    assert!(distinct.len() >= 4, "expected >= 4 distinct rendered theme colors at 2x HiDPI, got {}", distinct.len());
}

#[test]
fn ac4_matrix_export_and_out_of_process_northstar_audit_ui() {
    let root = repo_root();
    let out_dir = temp_target_dir("spkgpui-audit-matrix");
    let _guard = TempDirGuard(out_dir.clone());

    let summary = export_audit_matrix(&root, &out_dir).expect("export 4x4 audit matrix");
    assert_eq!(summary.frames_exported, 16);
    assert_eq!(summary.status_pairs_exported, 8);

    let ns_bin = resolve_fid_northstar_bin();
    let output = Command::new(ns_bin)
        .arg("audit-ui")
        .arg(&out_dir)
        .args(["--require-matrix", "--json"])
        .stdin(Stdio::null())
        .output()
        .expect("invoke fid-northstar audit-ui out-of-process");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "fid-northstar audit-ui failed (status={:?})\nstderr:\n{stderr}\nstdout:\n{stdout}",
        output.status.code()
    );

    let parsed = fid_canon::parse(stdout.trim().as_bytes()).expect("parse canonical audit-ui json");
    let CValue::Obj(obj) = parsed else {
        panic!("expected JSON object from audit-ui --json");
    };
    assert_eq!(obj.get("passed"), Some(&CValue::Bool(true)));
    assert_eq!(obj.get("matrix_complete"), Some(&CValue::Bool(true)));
    assert_eq!(obj.get("frames_audited"), Some(&CValue::Num(16.0)));
    assert_eq!(obj.get("a11y_format"), Some(&CValue::Str("gpui-debug".to_string())));
    assert_eq!(obj.get("a11y_completeness_pct"), Some(&CValue::Num(100.0)));
    assert_eq!(obj.get("cvd_moonshot_35_met"), Some(&CValue::Bool(true)));
    assert_eq!(obj.get("findings"), Some(&CValue::Arr(Vec::new())));
    eprintln!("[AC-4] fid-northstar audit-ui --require-matrix PASS: {stdout}");
}
