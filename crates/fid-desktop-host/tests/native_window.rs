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
use std::sync::{Mutex, MutexGuard};

const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

/// Serializes headless wgpu/WARP tests within one process so Windows `d3d10warp.dll` never hits
/// concurrent COM teardown access violations under default multi-threaded `cargo test`.
fn lock_gpu_test() -> MutexGuard<'static, ()> {
    static GPU_TEST_LOCK: Mutex<()> = Mutex::new(());
    GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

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
    let _gpu = lock_gpu_test();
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
        assert!(
            !report.inspection_conforms,
            "{rel}: untoleranced mesh/unmeasured CAD must never falsely report conforming"
        );
        let bytes = fs::read(&report.screenshot_path).expect("screenshot PNG must exist on disk");
        assert!(bytes.starts_with(&PNG_SIG), "{rel}: output must be a valid PNG file");
        assert!(bytes.len() > 1_000, "{rel}: PNG payload unexpectedly small ({} B)", bytes.len());
    }
}

#[test]
fn interactive_window_session_handles_drop_theme_ssao_hud_and_xrgb_packing() {
    let _gpu = lock_gpu_test();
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

    // Toggle help overlay, confirm Esc closes help first, then clears active Z-clip without quitting.
    assert!(!state.is_help_visible());
    state.apply_action(WindowAction::ToggleHelp).expect("open help");
    assert!(state.is_help_visible());
    let help_frame = state.render_composited_frame().expect("frame with help overlay").to_vec();
    assert_eq!(help_frame.len(), 480 * 360);
    state.apply_action(WindowAction::DismissOverlay).expect("Esc closes help");
    assert!(!state.is_help_visible());

    // Toggle SSAO, slice Z-clip, Esc clears Z-clip, run D0 inspection, and save auto-named PNG.
    state.apply_action(WindowAction::ToggleSsao).expect("toggle ssao");
    state.apply_action(WindowAction::AdjustZClip { delta: -0.30 }).expect("z-clip");
    assert!(state.camera().z_clip_frac < 0.99);
    state.apply_action(WindowAction::DismissOverlay).expect("Esc clears Z-clip");
    assert!((state.camera().z_clip_frac - 1.0).abs() < 1e-9);
    state.apply_action(WindowAction::RunInspection).expect("D0 inspection");
    assert!(
        state.status_line().contains("no tol limits"),
        "untoleranced STL status must report no tol limits, got: {}",
        state.status_line()
    );
    let render_info = state.session().render_info().expect("RenderInfo recorded");
    assert_ne!(render_info.adapter, "wgpu-adapter", "RenderInfo must report real adapter telemetry, not placeholder");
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
fn machine_capture_policy_settings_file_forbids_screenshots_and_fails_closed() {
    let dir = TempDirGuard::new("capture-policy");
    let user_settings = dir.path().join("user-settings.json");
    let machine_settings = dir.path().join("machine-settings.json");

    // 1. OS config path helpers already terminate in `settings.json` (never doubled).
    let sample_user = fid_store::settings::user_config_dir("linux", |k| {
        if k == "XDG_CONFIG_HOME" {
            Some(std::ffi::OsString::from("/tmp/mm-cfg"))
        } else {
            None
        }
    })
    .expect("linux user settings path");
    assert_eq!(sample_user.file_name().and_then(|s| s.to_str()), Some("settings.json"));
    assert_ne!(sample_user.parent().and_then(|p| p.file_name()).and_then(|s| s.to_str()), Some("settings.json"));

    // 2. Machine settings forbidding screenshots MUST resolve to Forbid via capture_policy_from_paths.
    fs::write(&machine_settings, r#"{"format":"fid-settings/1","values":{"capture.screenshots":"forbidden"}}"#)
        .expect("write machine settings");
    let forbidden =
        fid_desktop_host::DesktopSession::capture_policy_from_paths(user_settings.clone(), machine_settings.clone());
    assert!(
        !forbidden.check(MediaKind::Screenshot).is_allowed(),
        "machine capture.screenshots=forbidden must forbid screenshots"
    );

    // 3. Corrupted machine settings JSON must fail closed (never silently revert to allow).
    fs::write(&machine_settings, b"{not-valid-json").expect("write corrupted machine settings");
    let corrupt =
        fid_desktop_host::DesktopSession::capture_policy_from_paths(user_settings.clone(), machine_settings.clone());
    assert!(!corrupt.check(MediaKind::Screenshot).is_allowed(), "corrupted machine settings.json must fail closed");
}

#[test]
fn step_pmi_hud_reports_not_evaluated_and_render_info_tracks_visibility_and_cache() {
    let _gpu = lock_gpu_test();
    let dir = TempDirGuard::new("step-hud-vis");
    let cfg = WindowConfig {
        input_path: Some(repo_fixture("fixtures/io/cad/pmi/read/datums_dims.stp")),
        width: 480,
        height: 360,
        force_software: true,
        screenshot_dir: dir.path().to_path_buf(),
        ..WindowConfig::default()
    };
    let mut state = WindowSessionState::new(cfg).expect("STEP window state");
    state.apply_action(WindowAction::RunInspection).expect("STEP D0 inspection");
    assert!(
        state.status_line().contains("not evaluated"),
        "nominal-only STEP PMI HUD must report not evaluated, got: {}",
        state.status_line()
    );
    assert!(
        !state.status_line().contains("no tol limits"),
        "nominal-only STEP PMI HUD must NOT claim 'no tol limits': {}",
        state.status_line()
    );

    // Hidden entities via ViewState.visibility must report 0 displayed triangles & 0 displayed points,
    // cache hits must restore cached RenderInfo, and geometry reload must clear stale RenderInfo.
    let mut session = fid_desktop_host::DesktopSession::new().expect("session");
    let cfg_sw = fid_desktop_host::ViewportRenderConfig {
        width: 160,
        height: 120,
        preset: ViewPreset::Iso,
        ssao: false,
        force_software: true,
    };
    let _ = session.render_3d(cfg_sw).expect("initial cached render");
    let info_visible = session.render_info().expect("visible RenderInfo");
    assert!(info_visible.triangles.displayed > 0);
    assert!(info_visible.points.displayed > 0);

    let scene = fid_desktop_host::build_scene(session.geometry());
    let mut hidden_view = fid_desktop_host::build_view_state(session.geometry(), cfg_sw);
    for m in &scene.meshes {
        hidden_view.visibility.push(fid_view_state::state::VisibilityRule { entity: m.entity, visible: false });
    }
    for (entity, _) in &scene.points {
        hidden_view.visibility.push(fid_view_state::state::VisibilityRule { entity: *entity, visible: false });
    }
    let hidden_frame = session.render_3d_view(&hidden_view, false, true).expect("hidden frame");
    assert_eq!(hidden_frame.non_bg_pixels, 0);
    let info_hidden = session.render_info().expect("hidden RenderInfo");
    assert_eq!(info_hidden.triangles.displayed, 0, "hidden meshes must report 0 displayed triangles");
    assert_eq!(info_hidden.points.displayed, 0, "hidden points must report 0 displayed points");

    // Re-fetching the cached visible frame must restore the visible RenderInfo (not leave 0/0 stale).
    let _ = session.render_3d(cfg_sw).expect("cached visible hit");
    let info_restored = session.render_info().expect("restored RenderInfo");
    assert!(info_restored.triangles.displayed > 0, "cache hit must restore cached RenderInfo triangles");
    assert!(info_restored.points.displayed > 0, "cache hit must restore cached RenderInfo points");

    // Geometry invalidation clears stale RenderInfo until a new frame is rendered.
    session.load_demo();
    assert!(session.render_info().is_none(), "geometry reload must clear stale RenderInfo");
}

#[cfg(target_os = "windows")]
#[test]
fn windows_programdata_env_redirection_fails_closed_in_subprocess() {
    // Subprocess entry point when invoked by the parent test below.
    if std::env::var_os("FID_TEST_PROGRAMDATA_CHILD").is_some() {
        let out_dir = PathBuf::from(std::env::var_os("FID_TEST_OUT_DIR").expect("FID_TEST_OUT_DIR"));
        let session = fid_desktop_host::DesktopSession::new().expect("child session");
        assert!(
            session.check_capture_allowed(MediaKind::Screenshot).is_err(),
            "child process with spoofed/missing ProgramData MUST forbid screenshots"
        );
        let render_png = out_dir.join("render-spoof.png");
        let mut buf = Vec::new();
        let err_r = dispatch_cli(
            &[
                "render".to_string(),
                "--demo".to_string(),
                "--out".to_string(),
                render_png.display().to_string(),
                "--size".to_string(),
                "160x120".to_string(),
            ],
            &mut buf,
        )
        .expect_err("CLI render must fail closed under spoofed ProgramData");
        assert!(matches!(err_r, DesktopError::Capture(_)));
        assert!(!render_png.exists(), "refused CLI render must not write PNG");

        let inspect_dir = out_dir.join("inspect-spoof");
        let err_i = dispatch_cli(
            &[
                "inspect".to_string(),
                "--demo".to_string(),
                "--out".to_string(),
                inspect_dir.display().to_string(),
                "--size".to_string(),
                "160x120".to_string(),
            ],
            &mut buf,
        )
        .expect_err("CLI inspect must fail closed under spoofed ProgramData");
        assert!(matches!(err_i, DesktopError::Capture(_)));
        assert!(!inspect_dir.exists(), "refused CLI inspect must write zero partial artifacts");
        return;
    }

    let dir = TempDirGuard::new("win-pd-subproc");
    let spoof_abs = dir.path().join("fake-programdata");
    fs::create_dir_all(&spoof_abs).expect("create fake ProgramData dir");
    let exe = std::env::current_exe().expect("test binary path");

    for (tag, val) in [
        ("unset", None),
        ("relative", Some(std::ffi::OsString::from("relative\\pd"))),
        ("redirected_abs", Some(spoof_abs.as_os_str().to_os_string())),
    ] {
        let child_out = dir.path().join(tag);
        fs::create_dir_all(&child_out).expect("child out dir");
        let mut cmd = std::process::Command::new(&exe);
        cmd.args(["--exact", "windows_programdata_env_redirection_fails_closed_in_subprocess", "--nocapture"])
            .env("FID_TEST_PROGRAMDATA_CHILD", "1")
            .env("FID_TEST_OUT_DIR", &child_out);
        match val {
            Some(v) => {
                cmd.env("ProgramData", v);
            }
            None => {
                cmd.env_remove("ProgramData");
            }
        }
        let status = cmd.status().expect("spawn child test");
        assert!(status.success(), "child test failed for ProgramData case `{tag}`");
    }
}

#[test]
fn cli_open_headless_smoke_and_info_json_expose_w1_m1_window_and_policies() {
    let _gpu = lock_gpu_test();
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
