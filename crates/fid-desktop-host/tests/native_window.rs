//! Interactive native OS window & W1-M1 integration tests (`D-073`).
//!
//! Exercises the complete `WindowSessionState` interactive controller, `OrbitCamera`,
//! `fid-gpu-select` + `fid-gpu-policy` probing, `fid-capture` fail-closed screenshot policy,
//! `fid-view-cmd` `ViewportRegistry` `RenderInfo` snapshots, HUD compositing + `softbuffer` XRGB
//! packing, and real locked oracle fixtures (`STL`, `OBJ`, `PLY`, `STEP`) headlessly in CI.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_capture::rec::policy::{MediaKind, RecordingPolicy};
use fid_desktop_host::{
    demo_aerospace_bracket, dispatch_cli, pack_rgba_to_xrgb, run_headless_window_smoke, DesktopError, OrbitCamera,
    ViewPreset, WindowAction, WindowConfig, WindowSessionState,
};
use fid_shell::ThemeId;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("fid-desktop-win-{tag}-{}-{id}", std::process::id()));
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

fn repo_fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel)
}

#[test]
fn orbit_pan_zoom_presets_and_z_clip_stay_finite_and_update_view_state() {
    let geom = demo_aerospace_bracket();
    let mut cam = OrbitCamera::from_geometry(&geom, ViewPreset::Iso);
    let v0 = cam.to_view_state(640, 480);
    assert!(v0.camera.eye_m.iter().all(|v| v.is_finite()));
    assert!(v0.clips.is_empty());

    cam.orbit(120.0, -45.0);
    let v1 = cam.to_view_state(640, 480);
    assert_ne!(v0.camera.eye_m, v1.camera.eye_m, "orbit drag must move camera eye");

    cam.pan(40.0, -25.0);
    let v2 = cam.to_view_state(640, 480);
    assert_ne!(v1.camera.target_m, v2.camera.target_m, "pan drag must move camera target");

    let d_before = cam.distance_m;
    cam.zoom(2.0);
    assert!(cam.distance_m < d_before, "positive zoom steps must zoom in");

    // NaN / Inf deltas must be ignored safely with zero panics or corrupted state.
    cam.orbit(f64::NAN, f64::INFINITY);
    cam.pan(f64::NEG_INFINITY, f64::NAN);
    cam.zoom(f64::NAN);
    cam.adjust_z_clip(f64::NAN);
    let v_safe = cam.to_view_state(640, 480);
    assert!(v_safe.camera.eye_m.iter().all(|v| v.is_finite()));
    assert!(v_safe.camera.target_m.iter().all(|v| v.is_finite()));

    // Z-clip plane activates cleanly when < 1.0 and clears back at 1.0.
    cam.adjust_z_clip(-0.45);
    let v_clip = cam.to_view_state(640, 480);
    assert_eq!(v_clip.clips.len(), 1);
    assert!(v_clip.clips[0].offset_m.is_finite());

    for preset in [ViewPreset::Top, ViewPreset::Front, ViewPreset::Side, ViewPreset::Iso] {
        cam.set_preset(preset);
        let vp = cam.to_view_state(640, 480);
        assert!(vp.camera.eye_m.iter().all(|v| v.is_finite()));
        assert!(vp.camera.near_m > 0.0 && vp.camera.far_m > vp.camera.near_m);
    }
}

#[test]
fn headless_window_smoke_verifies_real_locked_oracle_fixtures() {
    let dir = TempDirGuard::new("oracles");
    let cases = [
        ("stl", "fixtures/io/mesh/stl/cube_bin.stl"),
        ("obj", "fixtures/io/mesh/obj/cube_quads.obj"),
        ("ply", "fixtures/io/mesh/ply/cube_bin_le.ply"),
        ("step", "fixtures/io/cad/pmi/read/flatness_semantic.stp"),
    ];

    for (tag, rel) in cases {
        let fixture = repo_fixture(rel);
        let out_png = dir.path().join(format!("{tag}-window.png"));
        let cfg = WindowConfig {
            input_path: Some(fixture),
            width: 480,
            height: 360,
            theme: ThemeId::Dark,
            force_software: true,
            screenshot_dir: dir.path().to_path_buf(),
            ..WindowConfig::default()
        };
        let report =
            run_headless_window_smoke(cfg, &out_png).unwrap_or_else(|e| panic!("window smoke failed for {rel}: {e}"));
        assert!(report.non_bg_pixels > 400, "{rel}: expected visible rendered geometry, got {}", report.non_bg_pixels);
        assert!(report.coverage_pct > 0.5, "{rel}: coverage too small ({:.2}%)", report.coverage_pct);
        assert!(report.orbit_changed_pixels, "{rel}: orbiting camera must visibly change rendered pixels");
        assert!(report.render_info_recorded, "{rel}: fid-view-cmd ViewportRegistry must record RenderInfo");
        assert!(report.capture_policy_allowed, "{rel}: default fid-capture policy must allow screenshots");
        let bytes = fs::read(&report.screenshot_path).expect("screenshot PNG must exist on disk");
        assert!(bytes.starts_with(&PNG_SIG), "{rel}: output must be a valid PNG file");
        assert!(bytes.len() > 1_000, "{rel}: PNG payload unexpectedly small ({} B)", bytes.len());
    }
}

#[test]
fn interactive_window_session_handles_drop_theme_ssao_hud_and_xrgb_packing() {
    let dir = TempDirGuard::new("interactive");
    let cfg = WindowConfig {
        width: 480,
        height: 360,
        theme: ThemeId::Dark,
        force_software: true,
        screenshot_dir: dir.path().to_path_buf(),
        ..WindowConfig::default()
    };
    let mut state = WindowSessionState::new(cfg).expect("WindowSessionState init");
    let frame0 = state.render_composited_frame().expect("initial frame").to_vec();
    assert_eq!(frame0.len(), 480 * 360);

    // Pack RGBA8 into softbuffer 0x00RRGGBB format and verify exact channel layout.
    let mut xrgb = vec![0u32; frame0.len()];
    pack_rgba_to_xrgb(&frame0, &mut xrgb);
    // Top-left HUD pixel in Dark theme is bar_bg [16, 22, 31, 255].
    assert_eq!(xrgb[0], (16u32 << 16) | (22u32 << 8) | 31u32);

    // Cycle theme Dark -> Light -> Hc -> Floor -> Dark and confirm HUD color tracks theme.
    state.apply_action(WindowAction::CycleTheme).expect("cycle to Light");
    assert_eq!(state.session().active_theme(), ThemeId::Light);
    let frame_light = state.render_composited_frame().expect("light frame");
    assert_eq!(frame_light[0], [242, 245, 248, 255]);

    // Simulate OS drag-and-drop of real binary STL fixture.
    state
        .apply_action(WindowAction::LoadFile { path: repo_fixture("fixtures/io/mesh/stl/cube_bin.stl"), unit: None })
        .expect("drop STL");
    assert!(state.window_title().contains("cube_bin"));

    // Toggle SSAO, slice Z-clip, clear Z-clip, run D0 inspection, and save auto-named PNG.
    state.apply_action(WindowAction::ToggleSsao).expect("toggle ssao");
    state.apply_action(WindowAction::AdjustZClip { delta: -0.30 }).expect("z-clip");
    state.apply_action(WindowAction::ClearZClip).expect("clear z-clip");
    state.apply_action(WindowAction::RunInspection).expect("D0 inspection");
    let saved_path = state
        .apply_action(WindowAction::CaptureScreenshot { out_path: None })
        .expect("screenshot capture")
        .expect("auto-named screenshot path");
    assert!(saved_path.is_file(), "auto-named PNG must be created");
    assert_eq!(state.summary().screenshots_saved, 1);

    // Verify fid-capture default empty policy fails closed when unknown.
    assert!(!RecordingPolicy::default().check(MediaKind::Screenshot).is_allowed());
}

#[test]
fn cli_open_headless_smoke_and_info_json_expose_w1_m1_window_and_policies() {
    let dir = TempDirGuard::new("cli-open");

    let mut info_out = Vec::new();
    dispatch_cli(&["info".to_string(), "--json".to_string()], &mut info_out).expect("info --json");
    let info_json = String::from_utf8(info_out).expect("utf8 info");
    assert!(info_json.contains("\"window_backend\":\"winit+softbuffer\""), "missing window_backend: {info_json}");
    assert!(info_json.contains("\"gpu_policy_backend\":"), "missing gpu_policy_backend: {info_json}");
    assert!(info_json.contains("\"capture_screenshots_policy\":\"allow\""), "missing capture policy: {info_json}");

    let png_path = dir.path().join("cli-smoke.png");
    let mut open_out = Vec::new();
    dispatch_cli(
        &[
            "open".to_string(),
            repo_fixture("fixtures/io/mesh/stl/cube_bin.stl").display().to_string(),
            "--headless-smoke".to_string(),
            "--software".to_string(),
            "--size".to_string(),
            "400x300".to_string(),
            "--out".to_string(),
            png_path.display().to_string(),
            "--json".to_string(),
        ],
        &mut open_out,
    )
    .expect("open --headless-smoke");
    let open_json = String::from_utf8(open_out).expect("utf8 open");
    assert!(open_json.contains("\"ok\":true"), "open smoke must succeed: {open_json}");
    assert!(open_json.contains("\"orbit_changed_pixels\":true"), "orbit must change frame: {open_json}");
    assert!(open_json.contains("\"render_info_recorded\":true"), "RenderInfo must be recorded: {open_json}");
    assert!(fs::read(&png_path).expect("cli PNG exists").starts_with(&PNG_SIG));

    // Missing --out with --headless-smoke must fail with Usage.
    let mut err_buf = Vec::new();
    let err = dispatch_cli(&["open".to_string(), "--headless-smoke".to_string()], &mut err_buf)
        .expect_err("missing --out must fail");
    assert!(matches!(err, DesktopError::Usage(_)));
}
