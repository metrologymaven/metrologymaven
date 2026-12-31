//! Interactive native OS window & W1-M1 integration tests (`D-073`).
//!
//! Exercises the complete `WindowSessionState` interactive controller, `OrbitCamera`,
//! `fid-gpu-select` + `fid-gpu-policy` probing, `fid-capture` fail-closed screenshot policy,
//! `fid-view-cmd` `ViewportRegistry` `RenderInfo` snapshots, HUD compositing + `softbuffer` XRGB
//! packing, and real locked oracle fixtures (`STL`, `OBJ`, `PLY`, `STEP`) headlessly in CI.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_capture::rec::policy::{MediaKind, RecordingPolicy};
use fid_desktop_host::{
    build_comparison_scene_scaled, build_comparison_share_html, build_single_share_html, build_stepped_housing_sample,
    championship_tokens, classify_deviation, compare_scan_to_cad, compare_scan_to_cad_with_options,
    demo_aerospace_bracket, deterministic_sample_indices, dispatch_cli, import_geometry_bytes_with_explicit_unit,
    import_geometry_file, pack_rgba_to_xrgb, pick_compare_point, project_point_3d, run_headless_window_smoke,
    run_headless_window_smoke_with_html, signed_dev_srgb, step_tolerance_um, CompareOptions, CompareStage,
    DesktopError, DevZone, HudClickAction, OrbitCamera, VerdictKind, ViewPreset, WindowAction, WindowConfig,
    WindowSessionState, WorkerCompletion, MAX_SHARE_TRIS,
};
use fid_geo_frame::LengthUnit;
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

    // Pack RGBA8 into softbuffer 0x00RRGGBB format and verify exact channel layout against Championship Dark viewport token.
    let mut xrgb = vec![0u32; frame0.len()];
    pack_rgba_to_xrgb(&frame0, &mut xrgb);
    let dark_vp = championship_tokens(ThemeId::Dark).viewport;
    assert_eq!(xrgb[0], (u32::from(dark_vp[0]) << 16) | (u32::from(dark_vp[1]) << 8) | u32::from(dark_vp[2]));

    // Cycle theme Dark -> Light -> Hc -> Floor -> Dark and confirm HUD color tracks Championship tokens
    // WITHOUT triggering a new 3D GPU render pass!
    let passes_before_theme = state.session().viewport_metrics().render_3d_passes;
    state.apply_action(WindowAction::CycleTheme).expect("cycle to Light");
    assert_eq!(state.session().active_theme(), ThemeId::Light);
    let frame_light = state.render_composited_frame().expect("light frame");
    assert_eq!(frame_light[0], championship_tokens(ThemeId::Light).viewport);
    assert_eq!(
        state.session().viewport_metrics().render_3d_passes,
        passes_before_theme,
        "theme cycle must recomposite HUD over cached raw 3D frame with zero new 3D passes"
    );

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

#[test]
fn wave3_sample_browser_studio_parity_focus_centering_and_zero_extra_3d_passes() {
    let _gpu = lock_gpu_test();
    let dir = TempDirGuard::new("w3-parity");

    // 1. Default sample matches Browser Studio bit-for-bit: Pt #21 +0.0300 mm, 2/195 out at ±0.025 mm,
    //    counts 2/6/187/0, Pt #22 +0.0274 mm; widening to ±0.050 mm -> IN TOLERANCE (0.0200 mm to spare).
    let cmp = build_stepped_housing_sample().expect("stepped housing sample");
    let sum25 = cmp.summarize(CompareStage::After, 25.0);
    assert_eq!(sum25.verdict, VerdictKind::OutOfTolerance);
    assert_eq!(sum25.worst_source_idx, Some(21));
    assert!((sum25.worst_dev_mm.expect("worst dev") - 0.0300).abs() < 0.0002);
    assert_eq!((sum25.n_over, sum25.n_near, sum25.n_in, sum25.n_under), (2, 6, 187, 0));
    assert_eq!(sum25.failing_indices.len(), 2);
    let second_pt = &cmp.points[sum25.failing_indices[1]];
    assert_eq!(second_pt.source_idx, 22);
    assert!((second_pt.after_dev_m.expect("pt22") * 1e3 - 0.0274).abs() < 0.0003);

    let sum50 = cmp.summarize(CompareStage::After, 50.0);
    assert_eq!(sum50.verdict, VerdictKind::InTolerance);
    assert_eq!((sum50.n_over, sum50.n_near, sum50.n_in, sum50.n_under), (0, 0, 195, 0));
    assert!(sum50.margin_text.contains("0.0200 mm to spare"), "got: {}", sum50.margin_text);
    assert!(!sum50.verdict.badge_text().to_ascii_lowercase().contains("out"));

    let sum_raw = cmp.summarize(CompareStage::Before, 25.0);
    assert_eq!(sum_raw.verdict, VerdictKind::NotLinedUp);
    assert!(sum_raw.headline_text.is_empty(), "Before stage must hide headline deviation number");

    // D0 reproducibility across repeated runs.
    let cmp2 = build_stepped_housing_sample().expect("second sample run");
    assert_eq!(cmp.icp_history_digest, cmp2.icp_history_digest);
    assert_eq!(cmp.before_field_digest, cmp2.before_field_digest);
    assert_eq!(cmp.after_field_digest, cmp2.after_field_digest);
    assert_eq!(cmp.icp_translation_m.map(f64::to_bits), cmp2.icp_translation_m.map(f64::to_bits));

    // 2. Focus Worst from maximum zoom centers Pt #21 within < 1 px of viewport center;
    //    HoverMove, CycleTheme, and ToggleHelp add ZERO 3D GPU passes.
    let cfg = WindowConfig {
        width: 1280,
        height: 800,
        theme: ThemeId::Dark,
        force_software: true,
        screenshot_dir: dir.path().to_path_buf(),
        ..WindowConfig::default()
    };
    let mut state = WindowSessionState::new(cfg).expect("sample studio");
    state.render_composited_frame().expect("initial frame");

    // Zoom way in + pan away, then FocusWorst -> lifted dot & reticle MUST land dead center (640, 400) within 0.5 px.
    state.apply_action(WindowAction::Zoom { steps: 10.0 }).expect("zoom in");
    state.apply_action(WindowAction::PanDrag { dx: 180.0, dy: -120.0 }).expect("pan away");
    state.apply_action(WindowAction::FocusWorst).expect("focus worst");
    let focused_idx = state.focused_point_idx().expect("focused idx");
    let (active_cmp, _) = state.active_comparison().expect("active comparison");
    let pt21_disp = active_cmp.display_point_m(focused_idx, CompareStage::After);
    let view = state.camera().to_view_state(1280, 800);
    let (sx, sy, _) = project_point_3d(pt21_disp, &view, 1280, 800).expect("projected lifted pt21");
    assert!(
        (sx - 640.0).abs() < 0.5 && (sy - 400.0).abs() < 0.5,
        "FocusWorst reticle/dot landed at ({sx:.2}, {sy:.2})"
    );

    state.render_composited_frame().expect("focused frame");
    let passes_fixed = state.session().viewport_metrics().render_3d_passes;
    state.apply_action(WindowAction::HoverMove { x: 640.0, y: 400.0 }).expect("hover");
    state.render_composited_frame().expect("hover frame");
    state.apply_action(WindowAction::CycleTheme).expect("theme");
    state.render_composited_frame().expect("theme frame");
    state.apply_action(WindowAction::ToggleHelp).expect("help");
    state.render_composited_frame().expect("help frame");
    state.apply_action(WindowAction::DismissOverlay).expect("close help");
    state.render_composited_frame().expect("closed help frame");
    assert_eq!(
        state.session().viewport_metrics().render_3d_passes,
        passes_fixed,
        "hover, theme cycle, and help overlay must incur zero extra 3D render passes"
    );

    // 3. Two sessions saving auto-named PNGs to the same folder produce two distinct files.
    let p1 = state.apply_action(WindowAction::CaptureScreenshot { out_path: None }).expect("png 1").expect("path 1");
    let mut state2 = WindowSessionState::new(WindowConfig {
        width: 640,
        height: 480,
        force_software: true,
        screenshot_dir: dir.path().to_path_buf(),
        ..WindowConfig::default()
    })
    .expect("session 2");
    let p2 = state2.apply_action(WindowAction::CaptureScreenshot { out_path: None }).expect("png 2").expect("path 2");
    assert_ne!(p1, p2, "two sessions saving PNGs to one folder must never overwrite each other");
    assert!(p1.is_file() && p2.is_file());
}

#[test]
fn wave3_fail_closed_xyz_csv_ingest_and_locked_stl_obj_compare_oracles() {
    let _gpu = lock_gpu_test();
    let dir = TempDirGuard::new("w3-oracles");

    // 1. Fail-closed XYZ/CSV matrix.
    let good_hdr = b"X(mm),Y(mm),Z(mm)\n1.25,2.50,-3.75\n0,0,0\n";
    let g_ok = import_geometry_bytes_with_explicit_unit("ok.csv", Path::new("ok.csv"), good_hdr, None)
        .expect("ordered X,Y,Z(mm) header must pass");
    assert_eq!(g_ok.declared_unit, Some(LengthUnit::Mm));
    assert_eq!(g_ok.points_m.len(), 2);
    assert!((g_ok.points_m[0][0] - 0.00125).abs() < 1e-12);

    let ws_ok = b"1.25 2.50 -3.75\n0 0 0\n";
    let g_ws = import_geometry_bytes_with_explicit_unit("ok.xyz", Path::new("ok.xyz"), ws_ok, Some(LengthUnit::Mm))
        .expect("whitespace XYZ must pass");
    assert_eq!(g_ws.points_m.len(), 2);

    // Header conflict with explicit --unit fails closed.
    assert!(
        import_geometry_bytes_with_explicit_unit("ok.csv", Path::new("ok.csv"), good_hdr, Some(LengthUnit::In))
            .is_err(),
        "conflicting header mm vs supplied in must fail closed"
    );

    for (tag, bad) in [
        ("swapped", "Y,X,Z\n1,2,3\n"),
        ("mixed_units", "X(mm),Y(in),Z(mm)\n1,2,3\n"),
        ("partial_units", "X(mm),Y,Z\n1,2,3\n"),
        ("eu_semicolon_comma", "X(mm);Y(mm);Z(mm)\n60,40;-5,00;40,00\n"),
        ("malformed_row1", "61,4O,-5\n1,2,3\n"),
        ("nan_row1", "NaN,1,2\n1,2,3\n"),
        ("rgb_header", "R,G,B\n1,2,3\n"),
        ("inconsistent_cols", "X(mm),Y(mm),Z(mm)\n1,2,3,4\n"),
        ("pts_mismatch", "5\n1 2 3\n4 5 6\n"),
    ] {
        let fname = if tag == "pts_mismatch" { "bad.pts" } else { "bad.csv" };
        let res = import_geometry_bytes_with_explicit_unit(fname, Path::new(fname), bad.as_bytes(), None);
        assert!(res.is_err(), "malformed XYZ/CSV case `{tag}` MUST fail closed");
    }

    // 2. Locked binary STL & OBJ cubes preserve 8 welded vertices + 12 closed triangles.
    for rel in ["fixtures/io/mesh/stl/cube_bin.stl", "fixtures/io/mesh/obj/cube_quads.obj"] {
        let geom = import_geometry_file(&repo_fixture(rel), LengthUnit::Mm).expect("import locked cube");
        let idx = geom.indexed_mesh.as_ref().expect("indexed topology preserved");
        assert_eq!(idx.verts_m.len(), 8, "{rel}: expected 8 welded cube vertices");
        assert_eq!(idx.tris.len(), 12, "{rel}: expected 12 cube triangles");
    }

    // 3. Signed distance oracle (+30 um / -30 um / ±25 um boundary / +25.001 um out) on locked STL cube.
    let cube =
        import_geometry_file(&repo_fixture("fixtures/io/mesh/stl/cube_bin.stl"), LengthUnit::Mm).expect("stl cube");
    // Build a 6-face scan covering all 6 cube faces [0..10 mm] plus controlled +30 um and -30 um defects.
    let mut scan_lines = vec!["X(mm),Y(mm),Z(mm)".to_string()];
    let cmin = cube.bbox_min;
    let cmax = cube.bbox_max;
    let to_mm = |v: f64| v * 1000.0;
    let (x0, x1) = (to_mm(cmin[0]), to_mm(cmax[0]));
    let (y0, y1) = (to_mm(cmin[1]), to_mm(cmax[1]));
    let (z0, z1) = (to_mm(cmin[2]), to_mm(cmax[2]));
    for i in 1..=3 {
        for j in 1..=3 {
            let fx = x0 + (x1 - x0) * (i as f64 / 4.0);
            let fy = y0 + (y1 - y0) * (j as f64 / 4.0);
            let fz = z0 + (z1 - z0) * (j as f64 / 4.0);
            scan_lines.push(format!("{fx:.6},{fy:.6},{z0:.6}"));
            scan_lines.push(format!("{fx:.6},{fy:.6},{z1:.6}"));
            scan_lines.push(format!("{fx:.6},{y0:.6},{fz:.6}"));
            scan_lines.push(format!("{fx:.6},{y1:.6},{fz:.6}"));
            scan_lines.push(format!("{x0:.6},{fy:.6},{fz:.6}"));
            scan_lines.push(format!("{x1:.6},{fy:.6},{fz:.6}"));
        }
    }
    let mx = 0.5 * (x0 + x1);
    let my = 0.5 * (y0 + y1);
    scan_lines.push(format!("{mx:.6},{my:.6},{:.6}", z1 + 0.030)); // +30 um outward
    scan_lines.push(format!("{:.6},{my:.6},{:.6}", mx + 0.5, z1 - 0.030)); // -30 um inward
    let scan_csv = scan_lines.join("\n");
    let scan_path = dir.path().join("cube_scan.csv");
    fs::write(&scan_path, &scan_csv).expect("write scan csv");
    let scan_geom = import_geometry_file(&scan_path, LengthUnit::Mm).expect("import scan csv");
    let cmp = compare_scan_to_cad(&cube, LengthUnit::Mm, &scan_geom, LengthUnit::Mm, false).expect("cube compare");
    let s25 = cmp.summarize(CompareStage::After, 25.0);
    assert_eq!(s25.verdict, VerdictKind::OutOfTolerance);
    assert!(s25.n_over >= 1 && s25.n_under >= 1, "expected both +30 um over and -30 um under defects");
    let worst_abs_um = s25.worst_dev_mm.expect("worst") * 1000.0;
    assert!(worst_abs_um.abs() > 26.0 && worst_abs_um.abs() < 34.0, "expected ~30 um defect, got {worst_abs_um:.2}");

    // 4. Plane-only degenerate scan MUST refuse alignment (never fabricate verdict).
    let mut flat_lines = vec!["X(mm),Y(mm),Z(mm)".to_string()];
    for i in 1..=5 {
        for j in 1..=4 {
            flat_lines.push(format!("{:.4},{:.4},{z1:.4}", x0 + i as f64, y0 + j as f64));
        }
    }
    let flat_scan = import_geometry_bytes_with_explicit_unit(
        "flat.csv",
        Path::new("flat.csv"),
        flat_lines.join("\n").as_bytes(),
        None,
    )
    .expect("flat csv");
    assert!(
        compare_scan_to_cad(&cube, LengthUnit::Mm, &flat_scan, LengthUnit::Mm, false).is_err(),
        "one-sided flat scan must fail closed (unobservable 6-DOF ICP)"
    );

    // 5. Deterministic sampling indices + 5,001-pt scan NEVER returns green InTolerance.
    let idx5001 = deterministic_sample_indices(5001, 5000);
    assert_eq!(idx5001.len(), 5000);
    assert_eq!(idx5001[0], 0);
    assert_eq!(idx5001[4999], 4999);
    let idx2m = deterministic_sample_indices(2_000_000, 5000);
    assert_eq!(idx2m.len(), 5000);
    assert_eq!(idx2m[0], 0);
    assert_eq!(idx2m[1], 400);
    assert_eq!(idx2m[4999], 1_999_600);

    let mut big_lines = vec!["X(mm),Y(mm),Z(mm)".to_string()];
    for k in 0..5001usize {
        let face = k % 6;
        let a = 0.05 + ((k / 6) % 29) as f64 / 30.0;
        let b = 0.05 + ((k / 174) % 29) as f64 / 30.0;
        let px = x0 + (x1 - x0) * a;
        let py = y0 + (y1 - y0) * b;
        let pz = z0 + (z1 - z0) * b;
        let p = match face {
            0 => [px, py, z0],
            1 => [px, py, z1],
            2 => [px, y0, pz],
            3 => [px, y1, pz],
            4 => [x0, py, pz],
            _ => [x1, py, pz],
        };
        big_lines.push(format!("{:.5},{:.5},{:.5}", p[0], p[1], p[2]));
    }
    let big_scan = import_geometry_bytes_with_explicit_unit(
        "big5001.csv",
        Path::new("big5001.csv"),
        big_lines.join("\n").as_bytes(),
        None,
    )
    .expect("5001 csv");
    let big_cmp = compare_scan_to_cad(&cube, LengthUnit::Mm, &big_scan, LengthUnit::Mm, false).expect("5001 compare");
    assert!(big_cmp.is_sampled());
    let big_sum = big_cmp.summarize(CompareStage::After, 25.0);
    assert_eq!(
        big_sum.verdict,
        VerdictKind::SampledZeroOut,
        "sampled 5001-pt scan with 0 out in subset MUST report SampledZeroOut, never InTolerance"
    );

    // 6. Both drop orders ([cad, scan] and [scan, cad]) produce identical results + stale worker ignored.
    let cad_path = repo_fixture("fixtures/io/mesh/stl/cube_bin.stl");
    let mut s_ab = WindowSessionState::new(WindowConfig {
        width: 480,
        height: 360,
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("s_ab");
    s_ab.apply_action(WindowAction::LoadComparePair {
        cad_path: cad_path.clone(),
        scan_path: scan_path.clone(),
        cad_unit: Some(LengthUnit::Mm),
        scan_unit: Some(LengthUnit::Mm),
    })
    .expect("pair AB");
    let mut s_ba = WindowSessionState::new(WindowConfig {
        width: 480,
        height: 360,
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("s_ba");
    s_ba.apply_action(WindowAction::LoadComparePair {
        cad_path: scan_path.clone(),
        scan_path: cad_path.clone(),
        cad_unit: Some(LengthUnit::Mm),
        scan_unit: Some(LengthUnit::Mm),
    })
    .expect("pair BA");
    let (cab, _) = s_ab.active_comparison().expect("cab");
    let (cba, _) = s_ba.active_comparison().expect("cba");
    assert_eq!(cab.after_field_digest, cba.after_field_digest, "both drop orders must produce identical digest");

    // Stale worker completion with mismatched generation is discarded cleanly.
    let before_digest = cab.after_field_digest;
    s_ab.apply_worker_completion(WorkerCompletion {
        generation: 99999,
        cad_path: cad_path.clone(),
        cad_bytes: Vec::new(),
        result: Err(DesktopError::Metrology("stale error".to_string())),
    });
    assert!(s_ab.error_banner().is_none(), "stale worker error must not overwrite active comparison");
    assert_eq!(s_ab.active_comparison().expect("still active").0.after_field_digest, before_digest);
}

#[test]
fn wave3_championship_tokens_match_site_json_and_hitboxes_meet_ergonomics() {
    let _gpu = lock_gpu_test();

    // 1. Verify exact byte-for-byte RGB parity between hud::championship_tokens and site/style-tokens.json!
    let json_raw = fs::read_to_string(repo_fixture("site/style-tokens.json")).expect("read site/style-tokens.json");
    let parsed = fid_canon::parse(json_raw.as_bytes()).expect("parse style-tokens.json");
    let themes_obj = match &parsed {
        fid_canon::CValue::Obj(root) => match root.get("themes") {
            Some(fid_canon::CValue::Obj(t)) => t,
            _ => panic!("missing themes object"),
        },
        _ => panic!("root not object"),
    };
    let parse_hex = |s: &str| -> [u8; 4] {
        let h = s.strip_prefix('#').expect("hex prefix");
        let r = u8::from_str_radix(&h[0..2], 16).expect("r");
        let g = u8::from_str_radix(&h[2..4], 16).expect("g");
        let b = u8::from_str_radix(&h[4..6], 16).expect("b");
        [r, g, b, 255]
    };
    for (name, tid) in
        [("light", ThemeId::Light), ("dark", ThemeId::Dark), ("hc", ThemeId::Hc), ("floor", ThemeId::Floor)]
    {
        let fid_canon::CValue::Obj(tmap) = themes_obj.get(name).expect("theme entry") else {
            panic!("theme {name} not object");
        };
        let rust_tok = championship_tokens(tid);
        let get = |k: &str| -> [u8; 4] {
            match tmap.get(k) {
                Some(fid_canon::CValue::Str(s)) => parse_hex(s),
                other => panic!("missing token {name}.{k}: {other:?}"),
            }
        };
        assert_eq!(rust_tok.paper, get("paper"), "{name}.paper");
        assert_eq!(rust_tok.sheet, get("sheet"), "{name}.sheet");
        assert_eq!(rust_tok.elevated, get("elevated"), "{name}.elevated");
        assert_eq!(rust_tok.viewport, get("viewport"), "{name}.viewport");
        assert_eq!(rust_tok.rule, get("rule"), "{name}.rule");
        assert_eq!(rust_tok.grid, get("grid"), "{name}.grid");
        assert_eq!(rust_tok.ink, get("ink"), "{name}.ink");
        assert_eq!(rust_tok.ink_2, get("ink-2"), "{name}.ink-2");
        assert_eq!(rust_tok.accent, get("accent"), "{name}.accent");
        assert_eq!(rust_tok.on_accent, get("on-accent"), "{name}.on-accent");
        assert_eq!(rust_tok.ok, get("ok"), "{name}.ok");
        assert_eq!(rust_tok.ok_soft, get("ok-soft"), "{name}.ok-soft");
        assert_eq!(rust_tok.ruby, get("ruby"), "{name}.ruby");
        assert_eq!(rust_tok.ruby_soft, get("ruby-soft"), "{name}.ruby-soft");
        assert_eq!(rust_tok.warn, get("warn"), "{name}.warn");
        assert_eq!(rust_tok.warn_soft, get("warn-soft"), "{name}.warn-soft");
        assert_eq!(rust_tok.steel, get("steel"), "{name}.steel");
        assert_eq!(rust_tok.steel_soft, get("steel-soft"), "{name}.steel-soft");
    }

    // 2. Verify zero overlapping hitboxes and >= 32px (>= 48px in Floor) button heights at 1280x800 & 960x640!
    for (w, h, theme, min_h) in
        [(1280, 800, ThemeId::Dark, 32), (960, 640, ThemeId::Light, 32), (1280, 800, ThemeId::Floor, 48)]
    {
        let mut st = WindowSessionState::new(WindowConfig {
            width: w,
            height: h,
            theme,
            force_software: true,
            ..WindowConfig::default()
        })
        .expect("hitbox studio");
        st.render_composited_frame().expect("render");
        let hbs = st.last_hitboxes();
        assert!(hbs.len() >= 6, "expected clickable HUD hitboxes at {w}x{h} {theme:?}");
        for (i, a) in hbs.iter().enumerate() {
            assert!(a.rect.h >= min_h, "hitbox '{}' height {} < {} at {w}x{h} {theme:?}", a.label, a.rect.h, min_h);
            for b in &hbs[i + 1..] {
                assert!(
                    !a.rect.intersects(&b.rect),
                    "overlapping hitboxes '{}' {:?} and '{}' {:?} at {w}x{h} {theme:?}",
                    a.label,
                    a.rect,
                    b.label,
                    b.rect
                );
            }
        }
    }
}

fn build_box_obj(lx: f64, ly: f64, lz: f64, invert_winding: bool, omit_top: bool) -> String {
    let verts = [
        [0.0, 0.0, 0.0],
        [lx, 0.0, 0.0],
        [lx, ly, 0.0],
        [0.0, ly, 0.0],
        [0.0, 0.0, lz],
        [lx, 0.0, lz],
        [lx, ly, lz],
        [0.0, ly, lz],
    ];
    let mut tris = vec![
        // Bottom (-Z)
        [1, 3, 2],
        [1, 4, 3],
        // Front (-Y)
        [1, 2, 6],
        [1, 6, 5],
        // Back (+Y)
        [4, 7, 3],
        [4, 8, 7],
        // Left (-X)
        [1, 5, 8],
        [1, 8, 4],
        // Right (+X)
        [2, 3, 7],
        [2, 7, 6],
    ];
    if !omit_top {
        // Top (+Z)
        tris.push([5, 6, 7]);
        tris.push([5, 7, 8]);
    }
    let mut s = String::new();
    for v in verts {
        s.push_str(&format!("v {:.16} {:.16} {:.16}\n", v[0], v[1], v[2]));
    }
    for t in tris {
        if invert_winding {
            s.push_str(&format!("f {} {} {}\n", t[0], t[2], t[1]));
        } else {
            s.push_str(&format!("f {} {} {}\n", t[0], t[1], t[2]));
        }
    }
    s
}

#[test]
fn wave3_north_star_gauge_block_icp_unit_equivalence_and_mesh_refusal_oracles() {
    // 1. Independent North Star Gauge Block (100 x 35 x 9 mm, 240 pts across all 6 faces,
    //    deterministic PRNG seed 0x05A1_0240, rigid pose + known +30 um & -28 um defects).
    let cad_mm_obj = build_box_obj(100.0, 35.0, 9.0, false, false);
    let cad_mm = import_geometry_bytes_with_explicit_unit(
        "gauge_block_mm.obj",
        Path::new("gauge_block_mm.obj"),
        cad_mm_obj.as_bytes(),
        Some(LengthUnit::Mm),
    )
    .expect("gauge block mm OBJ");

    let mut rng: u64 = 0x05A1_0240;
    let mut next_u01 = || -> f64 {
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let bits = (rng >> 11) as f64;
        bits / ((1u64 << 53) as f64)
    };

    let mut nominal_pts_mm: Vec<[f64; 3]> = Vec::with_capacity(240);
    // 40 points per face across all 6 faces (240 total), strictly interior (margin 10%..90%).
    for face in 0..6 {
        for _ in 0..40 {
            let u = 0.1 + 0.8 * next_u01();
            let v = 0.1 + 0.8 * next_u01();
            let p = match face {
                0 => [u * 100.0, v * 35.0, 0.0],
                1 => [u * 100.0, v * 35.0, 9.0],
                2 => [u * 100.0, 0.0, v * 9.0],
                3 => [u * 100.0, 35.0, v * 9.0],
                4 => [0.0, u * 35.0, v * 9.0],
                _ => [100.0, u * 35.0, v * 9.0],
            };
            nominal_pts_mm.push(p);
        }
    }
    // Inject known +30 um outward defect on top face (index 40) and -28 um inward defect on bottom (index 0).
    let mut raw_scan_mm = nominal_pts_mm.clone();
    raw_scan_mm[40][2] += 0.030; // +30 um outward on +Z face
    raw_scan_mm[0][2] += 0.028; // inward into -Z face -> -28 um signed deviation

    // Apply known rigid misalignment: R = Rz(3.2 deg) Ry(-2.1 deg) Rx(1.7 deg), t = [1.8, -1.1, 0.9] mm.
    let (sa, ca) = (1.7_f64.to_radians().sin(), 1.7_f64.to_radians().cos());
    let (sb, cb) = ((-2.1_f64).to_radians().sin(), (-2.1_f64).to_radians().cos());
    let (sc, cc) = (3.2_f64.to_radians().sin(), 3.2_f64.to_radians().cos());
    let rot = [
        [cc * cb, cc * sb * sa - sc * ca, cc * sb * ca + sc * sa],
        [sc * cb, sc * sb * sa + cc * ca, sc * sb * ca - cc * sa],
        [-sb, cb * sa, cb * ca],
    ];
    let trans_mm = [1.8, -1.1, 0.9];
    let xform = |p: &[f64; 3]| {
        [
            rot[0][0] * p[0] + rot[0][1] * p[1] + rot[0][2] * p[2] + trans_mm[0],
            rot[1][0] * p[0] + rot[1][1] * p[1] + rot[1][2] * p[2] + trans_mm[1],
            rot[2][0] * p[0] + rot[2][1] * p[1] + rot[2][2] * p[2] + trans_mm[2],
        ]
    };

    // 1a. Exact noise-free rigid pose recovery oracle (must recover inverse pose & zero deviation to < 0.05 um!).
    let mut clean_csv_mm = String::from("X(mm),Y(mm),Z(mm)\n");
    for p in &nominal_pts_mm {
        let q = xform(p);
        clean_csv_mm.push_str(&format!("{:.15},{:.15},{:.15}\n", q[0], q[1], q[2]));
    }
    let clean_scan = import_geometry_bytes_with_explicit_unit(
        "gauge_clean_mm.csv",
        Path::new("gauge_clean_mm.csv"),
        clean_csv_mm.as_bytes(),
        None,
    )
    .expect("clean scan mm");
    let clean_cmp = compare_scan_to_cad(&cad_mm, LengthUnit::Mm, &clean_scan, LengthUnit::Mm, false)
        .expect("clean north star ICP compare");
    assert!(
        clean_cmp.after_rms_um < 0.05,
        "noise-free ICP must recover zero RMS, got {:.4} um",
        clean_cmp.after_rms_um
    );
    assert_eq!(clean_cmp.summarize(CompareStage::After, 25.0).verdict, VerdictKind::InTolerance);

    // Analytical inverse ground-truth pose check: R_true_inv = R^T, t_true_inv = -R^T * t_m.
    let r_inv =
        [[rot[0][0], rot[1][0], rot[2][0]], [rot[0][1], rot[1][1], rot[2][1]], [rot[0][2], rot[1][2], rot[2][2]]];
    let tm = [trans_mm[0] * 1.0e-3, trans_mm[1] * 1.0e-3, trans_mm[2] * 1.0e-3];
    let t_inv = [
        -(r_inv[0][0] * tm[0] + r_inv[0][1] * tm[1] + r_inv[0][2] * tm[2]),
        -(r_inv[1][0] * tm[0] + r_inv[1][1] * tm[1] + r_inv[1][2] * tm[2]),
        -(r_inv[2][0] * tm[0] + r_inv[2][1] * tm[1] + r_inv[2][2] * tm[2]),
    ];
    let r_fit = clean_cmp.icp_rotation;
    let t_fit = clean_cmp.icp_translation_m;
    // trace(R_fit * R_inv^T) = 1 + 2*cos(theta)
    let mut trace = 0.0;
    for i in 0..3 {
        for j in 0..3 {
            trace += r_fit[i][j] * r_inv[i][j];
        }
    }
    let cos_th = ((trace - 1.0) * 0.5).clamp(-1.0, 1.0);
    let theta_err_rad = cos_th.acos();
    let dt_m = ((t_fit[0] - t_inv[0]).powi(2) + (t_fit[1] - t_inv[1]).powi(2) + (t_fit[2] - t_inv[2]).powi(2)).sqrt();
    assert!(theta_err_rad < 1.0e-7, "ICP rotation error {theta_err_rad:.3e} rad exceeds 1e-7 rad");
    assert!(dt_m < 1.0e-7, "ICP translation error {dt_m:.3e} m exceeds 1e-7 m");

    // 1b. Known +30 um outward (+Z) & -28 um inward (-Z) defects on top of the exact same rigid misalignment.
    let mut scan_csv_mm = String::from("X(mm),Y(mm),Z(mm)\n");
    let mut scan_csv_in = String::from("X(in),Y(in),Z(in)\n");
    for p in &raw_scan_mm {
        let q = xform(p);
        scan_csv_mm.push_str(&format!("{:.15},{:.15},{:.15}\n", q[0], q[1], q[2]));
        scan_csv_in.push_str(&format!("{:.17},{:.17},{:.17}\n", q[0] / 25.4, q[1] / 25.4, q[2] / 25.4));
    }
    let scan_mm = import_geometry_bytes_with_explicit_unit(
        "gauge_scan_mm.csv",
        Path::new("gauge_scan_mm.csv"),
        scan_csv_mm.as_bytes(),
        None,
    )
    .expect("scan mm");
    let cmp_mm = compare_scan_to_cad(&cad_mm, LengthUnit::Mm, &scan_mm, LengthUnit::Mm, false)
        .expect("north star gauge block ICP compare");

    // Verify both injected defects survive least-squares best-fit shift clearly outside ±25 um.
    let d40_um = cmp_mm.points[40].after_dev_m.expect("pt 40 dev") * 1.0e6;
    let d0_um = cmp_mm.points[0].after_dev_m.expect("pt 0 dev") * 1.0e6;
    assert!((d40_um - 30.0).abs() < 2.5, "expected ~+30 um defect (with LSQ shift), got {d40_um:.3} um");
    assert!((d0_um - (-28.0)).abs() < 2.5, "expected ~-28 um defect (with LSQ shift), got {d0_um:.3} um");
    let sum25 = cmp_mm.summarize(CompareStage::After, 25.0);
    assert_eq!(sum25.verdict, VerdictKind::OutOfTolerance);
    assert_eq!((sum25.n_over, sum25.n_under), (1, 1));

    // 2. Single-rounding Inch vs Millimetre Exact Equivalence Oracle (9 mm == 9/25.4 in).
    let cad_in_obj = build_box_obj(100.0 / 25.4, 35.0 / 25.4, 9.0 / 25.4, false, false);
    let cad_in = import_geometry_bytes_with_explicit_unit(
        "gauge_block_in.obj",
        Path::new("gauge_block_in.obj"),
        cad_in_obj.as_bytes(),
        Some(LengthUnit::In),
    )
    .expect("gauge block in OBJ");
    let scan_in = import_geometry_bytes_with_explicit_unit(
        "gauge_scan_in.csv",
        Path::new("gauge_scan_in.csv"),
        scan_csv_in.as_bytes(),
        None,
    )
    .expect("scan in");
    let cmp_in = compare_scan_to_cad(&cad_in, LengthUnit::In, &scan_in, LengthUnit::In, false)
        .expect("inch gauge block compare");
    for i in 0..cmp_mm.points.len() {
        let vm = cmp_mm.points[i].after_dev_m.expect("mm dev");
        let vi = cmp_in.points[i].after_dev_m.expect("in dev");
        assert!((vm - vi).abs() < 1.0e-11, "inch vs mm deviation mismatch at pt {i}: mm={vm:.15}, in={vi:.15}");
    }

    // 3. Open 5-face mesh AND inverted-winding inside-out mesh MUST both fail closed!
    let open_obj = build_box_obj(100.0, 35.0, 9.0, false, true);
    let open_cad = import_geometry_bytes_with_explicit_unit(
        "open_box.obj",
        Path::new("open_box.obj"),
        open_obj.as_bytes(),
        Some(LengthUnit::Mm),
    )
    .expect("open box obj");
    assert!(
        compare_scan_to_cad(&open_cad, LengthUnit::Mm, &scan_mm, LengthUnit::Mm, false).is_err(),
        "open non-watertight 5-face mesh MUST fail closed"
    );

    let inv_obj = build_box_obj(100.0, 35.0, 9.0, true, false);
    let inv_cad = import_geometry_bytes_with_explicit_unit(
        "inverted_box.obj",
        Path::new("inverted_box.obj"),
        inv_obj.as_bytes(),
        Some(LengthUnit::Mm),
    )
    .expect("inverted box obj");
    assert!(
        compare_scan_to_cad(&inv_cad, LengthUnit::Mm, &scan_mm, LengthUnit::Mm, false).is_err(),
        "inward-wound inverted mesh MUST fail closed"
    );
}

#[test]
fn wave3_adversarial_p0_p1_regression_gates() {
    let _gpu = lock_gpu_test();
    let dir = TempDirGuard::new("w3-adv-reg");

    // 1. Sub-micron CLI tolerance MUST fail closed (never widen 0.5 um -> 1.0 um!).
    for bad_args in [
        vec!["open", "--tol-um", "0.5", "--headless-smoke", "--out", "x.png"],
        vec!["open", "--tol", "0.0005", "--headless-smoke", "--out", "x.png"],
        vec!["open", "--scan", "missing.csv", "--tol-um", "50", "--headless-smoke", "--out", "x.png"],
        vec!["open", "--demo", "cube.stl", "--headless-smoke", "--out", "x.png"],
    ] {
        let argv: Vec<String> = bad_args.into_iter().map(String::from).collect();
        let err = dispatch_cli(&argv, &mut Vec::new()).expect_err(&format!("must reject {argv:?}"));
        assert!(matches!(err, DesktopError::Usage(_)), "expected Usage error for {argv:?}, got {err:?}");
    }

    // 2. Exact ±25 um boundary consistency across classify_deviation, signed_dev_srgb, and summarize!
    let exact_pos = 25.0e-6_f64;
    let exact_neg = -25.0e-6_f64;
    let next_pos = f64::from_bits(exact_pos.to_bits() + 1);
    let next_neg = -next_pos;
    assert_eq!(classify_deviation(exact_pos, 25.0), DevZone::Near);
    assert_eq!(classify_deviation(exact_neg, 25.0), DevZone::Near);
    assert_ne!(signed_dev_srgb(exact_pos, 25.0), [0.88, 0.14, 0.20], "exact +25 um must NOT be ruby");
    assert_ne!(signed_dev_srgb(exact_neg, 25.0), [0.08, 0.22, 0.84], "exact -25 um must NOT be cobalt");
    assert_eq!(classify_deviation(next_pos, 25.0), DevZone::Over);
    assert_eq!(classify_deviation(next_neg, 25.0), DevZone::Under);
    assert_eq!(signed_dev_srgb(next_pos, 25.0), [0.88, 0.14, 0.20], "1 ULP over +25 um MUST be ruby");
    assert_eq!(signed_dev_srgb(next_neg, 25.0), [0.08, 0.22, 0.84], "1 ULP under -25 um MUST be cobalt");

    // 3. Topology refusals: missing-bottom box (positive six_vol!), mixed-winding disconnected shells, collapsed weld!
    let box_obj = build_box_obj(100.0, 35.0, 9.0, false, false);
    // Missing bottom (omit the first 2 triangles of box_obj) still has positive aggregate signed volume!
    let mut no_bottom = String::new();
    let mut face_idx = 0usize;
    for ln in box_obj.lines() {
        if ln.starts_with("f ") {
            face_idx += 1;
            if face_idx <= 2 {
                continue;
            }
        }
        no_bottom.push_str(ln);
        no_bottom.push('\n');
    }
    let no_bottom_cad = import_geometry_bytes_with_explicit_unit(
        "no_bottom.obj",
        Path::new("no_bottom.obj"),
        no_bottom.as_bytes(),
        Some(LengthUnit::Mm),
    )
    .expect("no bottom obj");
    let valid_scan = import_geometry_bytes_with_explicit_unit(
        "scan.csv",
        Path::new("scan.csv"),
        b"X(mm),Y(mm),Z(mm)\n10,10,9\n50,20,9\n90,25,9\n20,0,4\n80,0,5\n20,35,4\n80,35,5\n0,15,4\n0,25,5\n100,15,4\n100,25,5\n50,15,9\n",
        None,
    )
    .expect("valid scan");
    let err_bot = compare_scan_to_cad(&no_bottom_cad, LengthUnit::Mm, &valid_scan, LengthUnit::Mm, false)
        .expect_err("missing-bottom open box MUST fail closed");
    assert!(err_bot.to_string().contains("closed watertight solid"), "got: {err_bot}");

    // Two disconnected boxes (1 outward + 1 inward) -> MUST fail closed on component count!
    let mut two_shells = build_box_obj(20.0, 20.0, 20.0, false, false);
    let second = build_box_obj(10.0, 10.0, 10.0, true, false);
    for ln in second.lines() {
        if let Some(rest) = ln.strip_prefix("v ") {
            let parts: Vec<f64> = rest.split_whitespace().map(|s| s.parse().unwrap()).collect();
            two_shells.push_str(&format!("v {:.6} {:.6} {:.6}\n", parts[0] + 50.0, parts[1], parts[2]));
        } else if let Some(rest) = ln.strip_prefix("f ") {
            let parts: Vec<usize> = rest.split_whitespace().map(|s| s.parse().unwrap()).collect();
            two_shells.push_str(&format!("f {} {} {}\n", parts[0] + 8, parts[1] + 8, parts[2] + 8));
        }
    }
    let two_cad = import_geometry_bytes_with_explicit_unit(
        "two_shells.obj",
        Path::new("two_shells.obj"),
        two_shells.as_bytes(),
        Some(LengthUnit::Mm),
    )
    .expect("two shells obj");
    let err_two = compare_scan_to_cad(&two_cad, LengthUnit::Mm, &valid_scan, LengthUnit::Mm, false)
        .expect_err("two disconnected shells MUST fail closed");
    assert!(err_two.to_string().contains("disconnected shell components"), "got: {err_two}");

    // Collapsed weld: ASCII STL with a triangle whose 2 vertices are 0.1 nm apart (< 1 nm weld grid) -> MUST fail closed!
    let collapsed_stl = "\
solid collapsed
facet normal 0 0 1
  outer loop
    vertex 0.0 0.0 0.0
    vertex 0.0000001 0.0 0.0
    vertex 0.0 10.0 0.0
  endloop
endfacet
endsolid collapsed
";
    let col_cad = import_geometry_bytes_with_explicit_unit(
        "collapsed.stl",
        Path::new("collapsed.stl"),
        collapsed_stl.as_bytes(),
        Some(LengthUnit::Mm),
    )
    .expect("collapsed stl");
    let err_col = compare_scan_to_cad(&col_cad, LengthUnit::Mm, &valid_scan, LengthUnit::Mm, false)
        .expect_err("collapsed 1nm weld MUST fail closed");
    assert!(err_col.to_string().contains("collapsed during 1 nm vertex welding"), "got: {err_col}");

    // 4. Duplicate header suffix `X(mm)[in]` AND adversarial 100,000-comma row MUST fail closed cleanly!
    assert!(
        import_geometry_bytes_with_explicit_unit(
            "dup.csv",
            Path::new("dup.csv"),
            b"X(mm)[in],Y(mm)[in],Z(mm)[in]\n1,2,3\n",
            None
        )
        .is_err(),
        "duplicate unit markers X(mm)[in] MUST fail closed"
    );
    let commas = ",".repeat(100_000);
    let err_cols = import_geometry_bytes_with_explicit_unit("bomb.csv", Path::new("bomb.csv"), commas.as_bytes(), None)
        .expect_err("100k comma bomb MUST fail closed");
    assert!(err_cols.to_string().contains("64-column"), "got: {err_cols}");

    // 5. CLI unitless two-file launch: enters ConfirmUnits interactively, FAILS CLOSED under --headless-smoke!
    let inch_cad_path = dir.path().join("block_in.obj");
    let inch_scan_path = dir.path().join("block_in.xyz");
    fs::write(&inch_cad_path, build_box_obj(1.0, 1.0, 1.0, false, false)).expect("write inch cad");
    fs::write(
        &inch_scan_path,
        "0.2 0.2 0.0\n0.8 0.8 0.0\n0.2 0.2 1.01\n0.8 0.8 1.0\n0.5 0.0 0.5\n0.5 1.0 0.5\n0.0 0.5 0.5\n1.0 0.5 0.5\n0.3 0.7 0.0\n0.7 0.3 1.0\n0.3 0.0 0.7\n0.7 1.0 0.3\n",
    )
    .expect("write inch xyz");
    let st_confirm = WindowSessionState::new(WindowConfig {
        input_path: Some(inch_cad_path.clone()),
        scan_path: Some(inch_scan_path.clone()),
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("interactive unitless pair enters ConfirmUnits");
    assert!(
        st_confirm.is_confirming_units(),
        "unitless two-file CLI open MUST enter ConfirmUnits instead of silently assuming mm!"
    );
    let err_hl = dispatch_cli(
        &[
            "open".to_string(),
            inch_cad_path.display().to_string(),
            inch_scan_path.display().to_string(),
            "--headless-smoke".to_string(),
            "--out".to_string(),
            dir.path().join("nope.png").display().to_string(),
        ],
        &mut Vec::new(),
    )
    .expect_err("unitless two-file --headless-smoke MUST fail closed");
    assert!(matches!(err_hl, DesktopError::Usage(_)), "got: {err_hl:?}");

    // 6. Confirm Units: NO double-scaling on declared-inch CSV (1.0 in == 25.4 mm, NEVER 645.16 mm!),
    //    AND STL (mm) + declared-inch CSV preselects (Mm, In), AND STL (mm) + declared-m CSV preselects (Mm, M)!
    let mm_cad_path = dir.path().join("cube_25_4mm.obj");
    fs::write(&mm_cad_path, build_box_obj(25.4, 25.4, 25.4, false, false)).expect("write 25.4mm cad");
    let decl_in_csv = dir.path().join("scan_1in.csv");
    fs::write(
        &decl_in_csv,
        "X(in),Y(in),Z(in)\n\
0.2,0.2,0\n0.8,0.2,0\n0.2,0.8,0\n0.8,0.8,0\n\
0.2,0.2,1\n0.8,0.2,1\n0.2,0.8,1\n0.8,0.8,1\n\
0.2,0,0.2\n0.8,0,0.2\n0.2,0,0.8\n0.8,0,0.8\n\
0.2,1,0.2\n0.8,1,0.2\n0.2,1,0.8\n0.8,1,0.8\n\
0,0.2,0.2\n0,0.8,0.2\n0,0.2,0.8\n0,0.8,0.8\n\
1,0.2,0.2\n1,0.8,0.2\n1,0.2,0.8\n1,0.8,0.8\n",
    )
    .expect("write 1in csv");
    let st_mix_in = WindowSessionState::new(WindowConfig {
        input_path: Some(mm_cad_path.clone()),
        scan_path: Some(decl_in_csv.clone()),
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("stl mm + csv in confirm");
    let pv_in = st_mix_in.pending_units_view().expect("ConfirmUnits active");
    assert_eq!(pv_in.cad_unit, LengthUnit::Mm, "STL should preselect mm");
    assert_eq!(pv_in.scan_unit, LengthUnit::In, "declared inch CSV should preselect in");
    assert!(
        (pv_in.scan_dims_mm[0] - 25.4).abs() < 0.05,
        "1-inch CSV must display 25.4 mm (NOT 645.16 mm!), got {:.2}",
        pv_in.scan_dims_mm[0]
    );

    // STL (60 mm) + LAS (0.060 m) preselects (Mm, M) cleanly with exact 60.0 mm display (zero double-scaling)!
    let build_las = |scale: [f64; 3], offset: [f64; 3], coords: &[[i32; 3]]| -> Vec<u8> {
        let mut hdr = vec![0u8; 227];
        hdr[0..4].copy_from_slice(b"LASF");
        hdr[24] = 1;
        hdr[25] = 2;
        hdr[94..96].copy_from_slice(&227u16.to_le_bytes());
        hdr[96..100].copy_from_slice(&227u32.to_le_bytes());
        hdr[104] = 0;
        hdr[105..107].copy_from_slice(&20u16.to_le_bytes());
        hdr[107..111].copy_from_slice(&(coords.len() as u32).to_le_bytes());
        hdr[131..139].copy_from_slice(&scale[0].to_le_bytes());
        hdr[139..147].copy_from_slice(&scale[1].to_le_bytes());
        hdr[147..155].copy_from_slice(&scale[2].to_le_bytes());
        hdr[155..163].copy_from_slice(&offset[0].to_le_bytes());
        hdr[163..171].copy_from_slice(&offset[1].to_le_bytes());
        hdr[171..179].copy_from_slice(&offset[2].to_le_bytes());
        for c in coords {
            let mut rec = [0u8; 20];
            rec[0..4].copy_from_slice(&c[0].to_le_bytes());
            rec[4..8].copy_from_slice(&c[1].to_le_bytes());
            rec[8..12].copy_from_slice(&c[2].to_le_bytes());
            hdr.extend_from_slice(&rec);
        }
        hdr
    };
    let las_path = dir.path().join("housing_m.las");
    fs::write(&las_path, build_las([0.001, 0.001, 0.001], [0.0, 0.0, 0.0], &[[0, 0, 0], [60, 44, 22]]))
        .expect("write 0.06m las");
    let cad_60mm_path = dir.path().join("housing_60mm.obj");
    fs::write(&cad_60mm_path, build_box_obj(60.0, 44.0, 22.0, false, false)).expect("write 60mm obj");
    let st_las = WindowSessionState::new(WindowConfig {
        input_path: Some(cad_60mm_path.clone()),
        scan_path: Some(las_path.clone()),
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("stl + las confirm");
    let pv_las = st_las.pending_units_view().expect("ConfirmUnits active for STL + LAS");
    assert_eq!(
        (pv_las.cad_unit, pv_las.scan_unit),
        (LengthUnit::Mm, LengthUnit::M),
        "STL (60) + LAS (0.06 m) must preselect (Mm, M)"
    );
    assert!((pv_las.scan_dims_mm[0] - 60.0).abs() < 0.05, "LAS X dim got {:.2}", pv_las.scan_dims_mm[0]);

    // STL (60 mm) + declared-m CSV (`X(m),Y(m),Z(m)`) ALSO preselects (Mm, M)!
    let decl_m_csv = dir.path().join("scan_m.csv");
    fs::write(&decl_m_csv, "X(m),Y(m),Z(m)\n0,0,0\n0.06,0.044,0.022\n").expect("write m csv");
    let st_m = WindowSessionState::new(WindowConfig {
        input_path: Some(cad_60mm_path.clone()),
        scan_path: Some(decl_m_csv.clone()),
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("stl + m csv confirm");
    let pv_m = st_m.pending_units_view().expect("ConfirmUnits for STL + m CSV");
    assert_eq!((pv_m.cad_unit, pv_m.scan_unit), (LengthUnit::Mm, LengthUnit::M));
    assert!((pv_m.scan_dims_mm[0] - 60.0).abs() < 0.05);

    // Replacement unitless scan dropped onto an active comparison MUST route through ConfirmUnits (never inherit old unit!).
    let mut st_rep = WindowSessionState::new(WindowConfig {
        input_path: Some(mm_cad_path.clone()),
        scan_path: Some(decl_in_csv.clone()),
        cad_unit: Some(LengthUnit::Mm),
        scan_unit: Some(LengthUnit::In),
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("initial mm+in compare");
    assert!(st_rep.active_comparison().is_some());
    st_rep
        .apply_action(WindowAction::DropFiles { paths: vec![inch_scan_path.clone()] })
        .expect("drop unitless replacement");
    assert!(
        st_rep.is_confirming_units(),
        "dropping a unitless replacement scan onto an active comparison MUST enter ConfirmUnits"
    );

    // 7. `I` (`RunInspection`) during comparison MUST NOT inspect hidden demo bracket!
    let mut st = WindowSessionState::new(WindowConfig {
        width: 1280,
        height: 800,
        force_software: true,
        screenshot_dir: dir.path().to_path_buf(),
        ..WindowConfig::default()
    })
    .expect("sample session");
    st.apply_action(WindowAction::RunInspection).expect("I during comparison is safe no-op");
    assert!(
        st.session().last_inspection().is_none(),
        "pressing I during comparison must NEVER run hidden demo bracket inspection!"
    );
    assert!(!st.status_line().contains("4/4 pass"));

    // 8. Toast (`Saved PNG`) stays populated even after FocusWorst + Help modal swallows clicks!
    st.apply_action(WindowAction::FocusWorst).expect("focus");
    st.apply_action(WindowAction::CaptureScreenshot { out_path: None }).expect("save png");
    assert!(st.toast_text().is_some_and(|t| t.contains("Saved PNG")), "toast must surface Saved PNG after FocusWorst");
    st.apply_action(WindowAction::ToggleHelp).expect("open help");
    assert!(st.is_help_visible());
    // Click on top-left corner while Help is open -> closes Help without firing FocusWorst or any button!
    st.apply_action(WindowAction::ClickAt { x: 40.0, y: 40.0 }).expect("click closes help");
    assert!(!st.is_help_visible());

    // 9. Worker A completing AFTER loading file B MUST be discarded (both Ok and Err)!
    let mut st_race = WindowSessionState::new(WindowConfig {
        input_path: Some(inch_cad_path.clone()),
        scan_path: Some(inch_scan_path.clone()),
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("race confirm");
    let job_a = st_race.take_pending_compare_job().expect("worker A started");
    // Before worker A finishes, user drops/loads file B!
    st_race
        .apply_action(WindowAction::LoadFile { path: mm_cad_path.clone(), unit: Some(LengthUnit::Mm) })
        .expect("load file B");
    // Now worker A returns a VALID comparison AND an error — BOTH must be completely discarded!
    let sample_ok = build_stepped_housing_sample().expect("ok payload");
    st_race.apply_worker_completion(WorkerCompletion {
        generation: job_a.0,
        cad_path: inch_cad_path.clone(),
        cad_bytes: Vec::new(),
        result: Ok(sample_ok),
    });
    assert!(st_race.active_comparison().is_none(), "stale worker A Ok must NOT replace newly loaded file B!");
    st_race.apply_worker_completion(WorkerCompletion {
        generation: job_a.0,
        cad_path: inch_cad_path.clone(),
        cad_bytes: Vec::new(),
        result: Err(DesktopError::Metrology("late failure".to_string())),
    });
    assert!(st_race.error_banner().is_none(), "stale worker A Err must NOT overwrite file B!");

    // 10. Optional visual capture of ALL states (High Contrast, Before Align, Confirm Units, Focus Worst, 200% HiDPI)
    //     when MM_CAPTURE_ALL_STATES_DIR is set (zero side effects in normal CI!).
    if let Ok(out_dir_str) = std::env::var("MM_CAPTURE_ALL_STATES_DIR") {
        let out_dir = PathBuf::from(out_dir_str);
        fs::create_dir_all(&out_dir).expect("create shot dir");
        let capture = |name: &str, cfg: WindowConfig, actions: &[WindowAction]| {
            let mut s = WindowSessionState::new(cfg).expect("shot session");
            s.render_composited_frame().expect("first frame");
            for act in actions {
                s.apply_action(act.clone()).expect("shot action");
            }
            s.render_composited_frame().expect("final frame");
            s.apply_action(WindowAction::CaptureScreenshot { out_path: Some(out_dir.join(name)) })
                .expect("save state png");
        };
        capture(
            "hc-tol25.png",
            WindowConfig { width: 1280, height: 800, theme: ThemeId::Hc, ..WindowConfig::default() },
            &[],
        );
        capture(
            "before-align.png",
            WindowConfig { width: 1280, height: 800, theme: ThemeId::Dark, ..WindowConfig::default() },
            &[WindowAction::SetStage(CompareStage::Before)],
        );
        capture(
            "confirm-units.png",
            WindowConfig {
                width: 1280,
                height: 800,
                theme: ThemeId::Dark,
                input_path: Some(mm_cad_path.clone()),
                scan_path: Some(decl_in_csv.clone()),
                ..WindowConfig::default()
            },
            &[],
        );
        capture(
            "focus-worst.png",
            WindowConfig { width: 1280, height: 800, theme: ThemeId::Dark, ..WindowConfig::default() },
            &[WindowAction::FocusWorst],
        );
        capture(
            "hidpi-200-dark.png",
            WindowConfig {
                width: 2560,
                height: 1600,
                scale_factor: 2.0,
                theme: ThemeId::Dark,
                ..WindowConfig::default()
            },
            &[],
        );
        capture(
            "hidpi-1280x800-2x.png",
            WindowConfig {
                width: 1280,
                height: 800,
                scale_factor: 2.0,
                theme: ThemeId::Dark,
                ..WindowConfig::default()
            },
            &[WindowAction::FocusWorst],
        );
        capture(
            "floor-1280x800-2x.png",
            WindowConfig {
                width: 1280,
                height: 800,
                scale_factor: 2.0,
                theme: ThemeId::Floor,
                ..WindowConfig::default()
            },
            &[WindowAction::FocusWorst],
        );
    }
}

/// Builds a closed watertight axis-aligned box OBJ subdivided `n × n` per face (`12 * n * n` triangles).
fn build_subdivided_box_obj(lx: f64, ly: f64, lz: f64, n: usize) -> String {
    let mut verts: Vec<[f64; 3]> = Vec::new();
    let mut tris: Vec<[usize; 3]> = Vec::new();
    let mut vmap = std::collections::BTreeMap::<(i64, i64, i64), usize>::new();
    let mut add_v = |p: [f64; 3]| -> usize {
        let key = ((p[0] * 1.0e6).round() as i64, (p[1] * 1.0e6).round() as i64, (p[2] * 1.0e6).round() as i64);
        if let Some(&id) = vmap.get(&key) {
            id
        } else {
            let id = verts.len() + 1;
            verts.push(p);
            vmap.insert(key, id);
            id
        }
    };
    let mut add_face = |origin: [f64; 3], du: [f64; 3], dv: [f64; 3]| {
        for i in 0..n {
            for j in 0..n {
                let u0 = i as f64 / n as f64;
                let u1 = (i + 1) as f64 / n as f64;
                let v0 = j as f64 / n as f64;
                let v1 = (j + 1) as f64 / n as f64;
                let pt = |u: f64, v: f64| {
                    [
                        origin[0] + du[0] * u + dv[0] * v,
                        origin[1] + du[1] * u + dv[1] * v,
                        origin[2] + du[2] * u + dv[2] * v,
                    ]
                };
                let p00 = add_v(pt(u0, v0));
                let p10 = add_v(pt(u1, v0));
                let p11 = add_v(pt(u1, v1));
                let p01 = add_v(pt(u0, v1));
                tris.push([p00, p10, p11]);
                tris.push([p00, p11, p01]);
            }
        }
    };
    // Outward CCW faces: +Z, -Z, -Y, +Y, -X, +X
    add_face([0.0, 0.0, lz], [lx, 0.0, 0.0], [0.0, ly, 0.0]);
    add_face([0.0, 0.0, 0.0], [0.0, ly, 0.0], [lx, 0.0, 0.0]);
    add_face([0.0, 0.0, 0.0], [lx, 0.0, 0.0], [0.0, 0.0, lz]);
    add_face([lx, ly, 0.0], [-lx, 0.0, 0.0], [0.0, 0.0, lz]);
    add_face([0.0, ly, 0.0], [0.0, -ly, 0.0], [0.0, 0.0, lz]);
    add_face([lx, 0.0, 0.0], [0.0, ly, 0.0], [0.0, 0.0, lz]);

    let mut out = String::with_capacity(verts.len() * 32 + tris.len() * 20);
    for v in verts {
        out.push_str(&format!("v {:.9} {:.9} {:.9}\n", v[0], v[1], v[2]));
    }
    for t in tris {
        out.push_str(&format!("f {} {} {}\n", t[0], t[1], t[2]));
    }
    out
}

#[test]
fn wave3_round3_monotonic_provenance_clip_bvh_hidpi_and_transactional_gates() {
    let _gpu = lock_gpu_test();
    let dir = TempDirGuard::new("w3-round3");

    // 1. Strictly monotonic tolerance stepping + NaN / invalid fail-closed everywhere!
    assert_eq!(step_tolerance_um(1.0, -1), 1.0);
    assert_eq!(step_tolerance_um(1.0, 1), 2.0);
    assert_eq!(step_tolerance_um(4.0, -1), 2.0, "tightening from 4 um must NEVER widen to 5 um!");
    assert_eq!(step_tolerance_um(4.0, 1), 5.0);
    assert_eq!(step_tolerance_um(300.0, 1), 500.0, "loosening from 300 um must NEVER tighten to 250 um!");
    assert_eq!(step_tolerance_um(300.0, -1), 250.0);
    assert_eq!(step_tolerance_um(5000.0, 1), 5000.0);
    assert_eq!(step_tolerance_um(5000.0, -1), 2500.0);

    assert_eq!(classify_deviation(f64::NAN, 25.0), DevZone::Over, "NaN deviation must fail closed, never In");
    assert_eq!(classify_deviation(0.0, f64::NAN), DevZone::Over, "NaN tol must fail closed, never In");
    assert_eq!(classify_deviation(0.0, 0.5), DevZone::Over, "sub-1um tol must fail closed, never In");

    let sample = build_stepped_housing_sample().expect("sample");
    assert_ne!(
        sample.summarize(CompareStage::After, f64::NAN).verdict,
        VerdictKind::InTolerance,
        "NaN summarize must NEVER return green InTolerance"
    );
    assert_eq!(sample.summarize(CompareStage::After, f64::NAN).verdict, VerdictKind::PartialCoverage);
    assert!(sample.summarize_checked(CompareStage::After, f64::NAN).is_err());
    assert!(sample.summarize_checked(CompareStage::After, 0.5).is_err());
    assert!(sample.summarize_checked(CompareStage::After, 25.0).is_ok());

    let mut st_tol = WindowSessionState::new(WindowConfig {
        width: 640,
        height: 480,
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("tol studio");
    assert!(st_tol.apply_action(WindowAction::SetToleranceUm(0.5)).is_err());
    assert!(st_tol.apply_action(WindowAction::SetToleranceUm(f64::NAN)).is_err());
    assert_eq!(st_tol.tolerance_um(), 25.0);

    // 2. LAS provenance: undeclared LAS requires confirmation & fails closed headless without --scan-unit;
    //    AND `--unit mm` scales ONLY undeclared files, never shrinking declared-metre files 1000x!
    let build_las = |scale: [f64; 3], coords: &[[i32; 3]]| -> Vec<u8> {
        let mut hdr = vec![0u8; 227];
        hdr[0..4].copy_from_slice(b"LASF");
        hdr[24] = 1;
        hdr[25] = 2;
        hdr[94..96].copy_from_slice(&227u16.to_le_bytes());
        hdr[96..100].copy_from_slice(&227u32.to_le_bytes());
        hdr[104] = 0;
        hdr[105..107].copy_from_slice(&20u16.to_le_bytes());
        hdr[107..111].copy_from_slice(&(coords.len() as u32).to_le_bytes());
        hdr[131..139].copy_from_slice(&scale[0].to_le_bytes());
        hdr[139..147].copy_from_slice(&scale[1].to_le_bytes());
        hdr[147..155].copy_from_slice(&scale[2].to_le_bytes());
        for c in coords {
            let mut rec = [0u8; 20];
            rec[0..4].copy_from_slice(&c[0].to_le_bytes());
            rec[4..8].copy_from_slice(&c[1].to_le_bytes());
            rec[8..12].copy_from_slice(&c[2].to_le_bytes());
            hdr.extend_from_slice(&rec);
        }
        hdr
    };
    let cad_60_path = dir.path().join("housing_60.obj");
    fs::write(&cad_60_path, build_box_obj(60.0, 44.0, 22.0, false, false)).expect("write 60mm box");
    let las_path = dir.path().join("housing_unspec.las");
    fs::write(&las_path, build_las([0.001, 0.001, 0.001], &[[0, 0, 0], [60, 44, 22]])).expect("write las");
    let las_geom = import_geometry_file(&las_path, LengthUnit::M).expect("read las");
    assert_eq!(las_geom.declared_unit, None, "LAS without CRS linear-unit metadata MUST have declared_unit=None");
    assert!(las_geom.format.is_unitless_format());
    let err_las_hl = dispatch_cli(
        &[
            "open".to_string(),
            cad_60_path.display().to_string(),
            las_path.display().to_string(),
            "--cad-unit".to_string(),
            "mm".to_string(),
            "--headless-smoke".to_string(),
            "--out".to_string(),
            dir.path().join("las_nope.png").display().to_string(),
        ],
        &mut Vec::new(),
    )
    .expect_err("LAS without --scan-unit MUST fail closed in headless mode");
    assert!(matches!(err_las_hl, DesktopError::Usage(_)));

    // Unitless CAD (mm) + declared-metre CSV (m) with general `--unit mm`: keeps declared scan in metres!
    let cad_25_path = dir.path().join("box_25_4mm.obj");
    fs::write(&cad_25_path, build_box_obj(25.4, 25.4, 25.4, false, false)).expect("write 25.4mm box");
    let mut scan_m_lines = vec!["X(m),Y(m),Z(m)".to_string()];
    for i in 1..=3 {
        for j in 1..=3 {
            let a = 0.0254 * (i as f64 / 4.0);
            let b = 0.0254 * (j as f64 / 4.0);
            scan_m_lines.push(format!("{a:.8},{b:.8},0.0"));
            scan_m_lines.push(format!("{a:.8},{b:.8},0.0254"));
            scan_m_lines.push(format!("{a:.8},0.0,{b:.8}"));
            scan_m_lines.push(format!("{a:.8},0.0254,{b:.8}"));
            scan_m_lines.push(format!("0.0,{a:.8},{b:.8}"));
            scan_m_lines.push(format!("0.0254,{a:.8},{b:.8}"));
        }
    }
    let scan_m_path = dir.path().join("box_scan_m.csv");
    fs::write(&scan_m_path, scan_m_lines.join("\n")).expect("write m scan");
    let st_unit_mix = WindowSessionState::new(WindowConfig {
        input_path: Some(cad_25_path.clone()),
        scan_path: Some(scan_m_path.clone()),
        unit: Some(LengthUnit::Mm),
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("--unit mm must fill unitless OBJ without shrinking declared-metre scan");
    let (cmp_mix, _) = st_unit_mix.active_comparison().expect("auto compared");
    assert_eq!(cmp_mix.cad_unit, LengthUnit::Mm);
    assert_eq!(cmp_mix.scan_unit, LengthUnit::M);
    assert!(cmp_mix.after_rms_um < 0.5, "got RMS {:.3} um (scan was shrunk!)", cmp_mix.after_rms_um);

    // 3. STEP preview rejected in BOTH CAD and scan roles BEFORE ICP!
    let cube_stl_path = repo_fixture("fixtures/io/mesh/stl/cube_bin.stl");
    let step_path = repo_fixture("fixtures/io/cad/pmi/read/flatness_semantic.stp");
    let err_step_scan = WindowSessionState::new(WindowConfig {
        input_path: Some(cube_stl_path.clone()),
        scan_path: Some(step_path.clone()),
        unit: Some(LengthUnit::Mm),
        force_software: true,
        ..WindowConfig::default()
    })
    .err()
    .expect("STL + STEP (STEP in scan role) MUST fail closed");
    assert!(err_step_scan.to_string().contains("STEP is view-only"), "got: {err_step_scan}");
    let cube_g = import_geometry_file(&cube_stl_path, LengthUnit::Mm).expect("cube");
    let step_g = import_geometry_file(&step_path, LengthUnit::Mm).expect("step");
    assert!(compare_scan_to_cad(&cube_g, LengthUnit::Mm, &step_g, LengthUnit::Mm, false).is_err());

    // 4. Exact section clip sign in pick_compare_point: clipped top plateau unpickable, unclipped lower step pickable!
    let mut st_clip = WindowSessionState::new(WindowConfig {
        width: 1280,
        height: 800,
        preset: ViewPreset::Top,
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("clip studio");
    // Cut at 70% height (`z_cut = 0.0154 m`): top plateau (0.022 m) is CLIPPED, lower step (0.012 m) is VISIBLE!
    st_clip.apply_action(WindowAction::AdjustZClip { delta: -0.30 }).expect("clip 70%");
    let view_clip = st_clip.camera().to_view_state(1280, 800);
    let (cmp_clip, _) = st_clip.active_comparison().expect("sample");
    let pt21_idx = cmp_clip.points.iter().position(|p| p.source_idx == 21).expect("pt21");
    let pt21_pos = cmp_clip.display_point_m(pt21_idx, CompareStage::After);
    let (sx21, sy21, _) = project_point_3d(pt21_pos, &view_clip, 1280, 800).expect("proj pt21");
    assert_ne!(
        pick_compare_point(cmp_clip, CompareStage::After, 25.0, &view_clip, 1280, 800, sx21, sy21, 12.0),
        Some(pt21_idx),
        "clipped top-plateau point MUST NOT be pickable under active Z-clip!"
    );
    // Find an unclipped lower-step point (z ~ 0.012 m, upward normal) and verify it IS pickable!
    let low_idx = cmp_clip
        .points
        .iter()
        .enumerate()
        .find(|(_, p)| p.after_m[2] > 0.010 && p.after_m[2] < 0.014 && p.surface_normal[2] > 0.8)
        .map(|(i, _)| i)
        .expect("lower step point");
    let low_pos = cmp_clip.display_point_m(low_idx, CompareStage::After);
    let (sxl, syl, _) = project_point_3d(low_pos, &view_clip, 1280, 800).expect("proj low");
    let picked_low = pick_compare_point(cmp_clip, CompareStage::After, 25.0, &view_clip, 1280, 800, sxl, syl, 12.0);
    assert_eq!(picked_low, Some(low_idx), "unclipped lower-step point MUST remain pickable under active Z-clip!");

    // 5. BVH-backed ray occlusion works accurately for meshes with > 8,192 triangles (9,408 tris)!
    let dense_obj = build_subdivided_box_obj(20.0, 20.0, 20.0, 28); // 12 * 28^2 = 9,408 tris
    let dense_cad = import_geometry_bytes_with_explicit_unit(
        "dense_9408.obj",
        Path::new("dense_9408.obj"),
        dense_obj.as_bytes(),
        Some(LengthUnit::Mm),
    )
    .expect("dense 9408 obj");
    let mut dense_scan_lines = vec!["X(mm),Y(mm),Z(mm)".to_string()];
    for i in 1..=3 {
        for j in 1..=3 {
            let a = 20.0 * (i as f64 / 4.0);
            let b = 20.0 * (j as f64 / 4.0);
            dense_scan_lines.push(format!("{a:.4},{b:.4},0.0"));
            dense_scan_lines.push(format!("{a:.4},{b:.4},20.0"));
            dense_scan_lines.push(format!("{a:.4},0.0,{b:.4}"));
            dense_scan_lines.push(format!("{a:.4},20.0,{b:.4}"));
            dense_scan_lines.push(format!("0.0,{a:.4},{b:.4}"));
            dense_scan_lines.push(format!("20.0,{a:.4},{b:.4}"));
        }
    }
    let dense_scan = import_geometry_bytes_with_explicit_unit(
        "dense_scan.csv",
        Path::new("dense_scan.csv"),
        dense_scan_lines.join("\n").as_bytes(),
        None,
    )
    .expect("dense scan");
    let dense_cmp =
        compare_scan_to_cad(&dense_cad, LengthUnit::Mm, &dense_scan, LengthUnit::Mm, false).expect("dense compare");
    assert_eq!(dense_cmp.cad_triangles_m.len(), 9_408, "expected > 8,192 triangles");
    // Ray from eye above +Z (0.01, 0.01, 0.10) toward bottom -Z face (0.01, 0.01, 0.0) MUST be occluded by top face!
    assert!(
        dense_cmp.ray_occluded([0.01, 0.01, 0.10], [0.0, 0.0, -1.0], 0.10, &[]),
        "BVH MUST occlude hidden point behind 9,408-triangle mesh wall!"
    );
    assert!(
        !dense_cmp.ray_occluded([0.01, 0.01, 0.10], [0.0, 0.0, -1.0], 0.08, &[]),
        "ray stopping at front +Z face (dist 0.08 m) must NOT self-occlude"
    );

    // 6. Transactional drop while Working leaves worker alive + clickable Cancel button on Working card!
    let unitless_xyz = dir.path().join("u_scan.xyz");
    fs::write(
        &unitless_xyz,
        "10 10 0\n50 30 0\n10 10 22\n50 30 22\n30 0 11\n30 44 11\n0 22 11\n60 22 11\n20 20 0\n40 20 22\n20 0 5\n40 44 15\n",
    )
    .expect("write xyz");
    let mut st_work = WindowSessionState::new(WindowConfig {
        input_path: Some(cad_60_path.clone()),
        scan_path: Some(unitless_xyz.clone()),
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("working setup");
    let job = st_work.take_pending_compare_job().expect("started working");
    assert!(st_work.is_working());
    st_work.render_composited_frame().expect("render working card");
    assert!(
        st_work.last_hitboxes().iter().any(|h| h.action == HudClickAction::CancelPending),
        "Working card MUST render a clickable Cancel button!"
    );
    // Drop a broken/nonexistent file AND drop 3 files while Working -> must NOT cancel active job!
    st_work
        .apply_action(WindowAction::DropFiles { paths: vec![dir.path().join("does_not_exist.stl")] })
        .expect("bad drop returns Ok with banner");
    assert!(st_work.is_working(), "bad single drop must NOT cancel active Working job!");
    st_work
        .apply_action(WindowAction::DropFiles { paths: vec![cad_60_path.clone(), unitless_xyz.clone(), las_path] })
        .expect("3-file drop returns Ok with banner");
    assert!(st_work.is_working(), "3-file drop must NOT cancel active Working job!");
    st_work.apply_worker_completion(WorkerCompletion {
        generation: job.0,
        cad_path: cad_60_path.clone(),
        cad_bytes: Vec::new(),
        result: Ok(sample.clone()),
    });
    assert!(st_work.active_comparison().is_some(), "original worker MUST still complete after rejected bad drops!");

    // 7. CancelPending restores BOTH previous StudioMode AND previous DesktopSession geometry!
    let mut st_cancel = WindowSessionState::new(WindowConfig {
        input_path: Some(cube_stl_path),
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("part A view");
    assert_eq!(st_cancel.session().geometry().label, "cube_bin.stl");
    st_cancel
        .apply_action(WindowAction::DropFiles { paths: vec![cad_60_path, unitless_xyz] })
        .expect("stage confirm over part A");
    assert!(st_cancel.is_confirming_units());
    assert_eq!(st_cancel.session().geometry().label, "housing_60.obj");
    st_cancel.apply_action(WindowAction::CancelPending).expect("cancel confirm");
    assert!(!st_cancel.is_confirming_units());
    assert!(st_cancel.active_comparison().is_none());
    assert_eq!(
        st_cancel.session().geometry().label,
        "cube_bin.stl",
        "CancelPending MUST restore previous DesktopSession 3D geometry (Part A)!"
    );

    // 8. 1280x800 @ 2.0x HiDPI: FocusWorst center (640, 400) is 100% unobstructed + 2x sprites scaled
    //    + hover clears Saved PNG toast + NextDefect after passing point starts at worst defect #0!
    let mut st_hi = WindowSessionState::new(WindowConfig {
        width: 1280,
        height: 800,
        scale_factor: 2.0,
        force_software: true,
        screenshot_dir: dir.path().to_path_buf(),
        ..WindowConfig::default()
    })
    .expect("1280x800 @ 2x studio");
    st_hi.apply_action(WindowAction::FocusWorst).expect("focus worst");
    st_hi.render_composited_frame().expect("render 1280x800@2x");
    assert!(
        !st_hi.last_occupied().iter().any(|r| r.contains(640, 400)),
        "at 1280x800 @ 2.0x, HUD panels MUST NOT cover FocusWorst center (640, 400)! occupied: {:?}",
        st_hi.last_occupied()
    );
    let hbs = st_hi.last_hitboxes();
    for (i, a) in hbs.iter().enumerate() {
        for b in &hbs[i + 1..] {
            assert!(!a.rect.intersects(&b.rect), "overlapping hitboxes at 1280x800@2x: '{}' vs '{}'", a.label, b.label);
        }
    }
    let sc1 = build_comparison_scene_scaled(&sample, CompareStage::After, 25.0, 1);
    let sc2 = build_comparison_scene_scaled(&sample, CompareStage::After, 25.0, 2);
    assert_eq!(sc2.points[0].1[0].size_px, sc1.points[0].1[0].size_px * 2, "2x HiDPI must double sprite size_px");

    // Hover over visible focused point clears Saved PNG toast immediately!
    st_hi.apply_action(WindowAction::CaptureScreenshot { out_path: None }).expect("save png");
    assert!(st_hi.toast_text().is_some());
    st_hi.apply_action(WindowAction::HoverMove { x: 640.0, y: 400.0 }).expect("hover pt21");
    assert!(st_hi.hovered_point_idx().is_some(), "should hover centered pt21");
    assert!(st_hi.toast_text().is_none(), "hovering a comparison point MUST clear Saved PNG toast!");

    // Clicking a passing point and pressing NextDefect MUST jump to failing index 0 (Pt #21), NOT index 1 (Pt #22)!
    let mut st_next = WindowSessionState::new(WindowConfig {
        width: 1280,
        height: 800,
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("next defect studio");
    st_next.render_composited_frame().expect("frame");
    let view_n = st_next.camera().to_view_state(1280, 800);
    let (cmp_n, _) = st_next.active_comparison().expect("cmp");
    let sum_n = cmp_n.summarize(CompareStage::After, 25.0);
    // Find a visible, unoccluded passing point not behind HUD panels and click it.
    let mut clicked_pass = false;
    for (idx, pt) in cmp_n.points.iter().enumerate() {
        if sum_n.failing_indices.contains(&idx) || pt.surface_normal[2] < 0.8 {
            continue;
        }
        let pos = cmp_n.display_point_m(idx, CompareStage::After);
        if let Some((sx, sy, _)) = project_point_3d(pos, &view_n, 1280, 800) {
            let (ix, iy) = (sx.round() as i32, sy.round() as i32);
            if !st_next.last_occupied().iter().any(|r| r.contains(ix, iy))
                && pick_compare_point(cmp_n, CompareStage::After, 25.0, &view_n, 1280, 800, sx, sy, 12.0) == Some(idx)
            {
                st_next.apply_action(WindowAction::ClickAt { x: sx, y: sy }).expect("click passing pt");
                assert_eq!(st_next.focused_point_idx(), Some(idx));
                clicked_pass = true;
                break;
            }
        }
    }
    assert!(clicked_pass, "expected at least one clickable passing point");
    st_next.apply_action(WindowAction::NextDefect).expect("next defect after passing click");
    assert_eq!(
        st_next.focused_point_idx(),
        Some(sum_n.failing_indices[0]),
        "NextDefect after clicking a passing point MUST jump to failing[0] (worst defect), not failing[1]!"
    );
}

#[test]
fn wave3_round4_las_scale_guard_roles_provenance_micro_bvh_clip_callout_and_floor_2x() {
    let _gpu = lock_gpu_test();
    let dir = TempDirGuard::new("w3-round4");

    let build_las = |scale: [f64; 3], coords: &[[i32; 3]]| -> Vec<u8> {
        let mut hdr = vec![0u8; 227];
        hdr[0..4].copy_from_slice(b"LASF");
        hdr[24] = 1;
        hdr[25] = 2;
        hdr[94..96].copy_from_slice(&227u16.to_le_bytes());
        hdr[96..100].copy_from_slice(&227u32.to_le_bytes());
        hdr[104] = 0;
        hdr[105..107].copy_from_slice(&20u16.to_le_bytes());
        hdr[107..111].copy_from_slice(&(coords.len() as u32).to_le_bytes());
        hdr[131..139].copy_from_slice(&scale[0].to_le_bytes());
        hdr[139..147].copy_from_slice(&scale[1].to_le_bytes());
        hdr[147..155].copy_from_slice(&scale[2].to_le_bytes());
        for c in coords {
            let mut rec = [0u8; 20];
            rec[0..4].copy_from_slice(&c[0].to_le_bytes());
            rec[4..8].copy_from_slice(&c[1].to_le_bytes());
            rec[8..12].copy_from_slice(&c[2].to_le_bytes());
            hdr.extend_from_slice(&rec);
        }
        hdr
    };

    // 1. Claude P1: STL + metre LAS with `--unit mm` MUST NEVER shrink LAS 1000x or pass a failing part green!
    let cad_60_path = dir.path().join("housing_60.obj");
    fs::write(&cad_60_path, build_box_obj(60.0, 44.0, 22.0, false, false)).expect("write 60mm box");
    let mut bad_las_pts = Vec::new();
    for i in 0..4i32 {
        for j in 0..4i32 {
            // Deliberately terrible +0.7 mm out-of-tolerance scan stored in metres (scale 0.0001 m).
            bad_las_pts.push([100 + i * 120, 80 + j * 90, 227]);
            bad_las_pts.push([100 + i * 120, 80 + j * 90, -7]);
        }
    }
    let las_m_path = dir.path().join("bad_scan_m.las");
    fs::write(&las_m_path, build_las([0.0001, 0.0001, 0.0001], &bad_las_pts)).expect("write bad metre las");

    // Interactive: `--unit mm` fills STL but leaves LAS in ConfirmUnits with (Mm, M) preselected!
    let st_las_mm = WindowSessionState::new(WindowConfig {
        input_path: Some(cad_60_path.clone()),
        scan_path: Some(las_m_path.clone()),
        unit: Some(LengthUnit::Mm),
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("STL + LAS with --unit mm enters ConfirmUnits");
    assert!(st_las_mm.is_confirming_units(), "general --unit mm MUST NOT skip ConfirmUnits for LAS!");
    let pv_las = st_las_mm.pending_units_view().expect("pending view");
    assert_eq!((pv_las.cad_unit, pv_las.scan_unit), (LengthUnit::Mm, LengthUnit::M));

    // Headless: `--unit mm` fails closed with Usage error recommending --cad-unit / --scan-unit!
    let err_las_unit = dispatch_cli(
        &[
            "open".to_string(),
            cad_60_path.display().to_string(),
            las_m_path.display().to_string(),
            "--unit".to_string(),
            "mm".to_string(),
            "--headless-smoke".to_string(),
            "--out".to_string(),
            dir.path().join("las_mm_nope.png").display().to_string(),
        ],
        &mut Vec::new(),
    )
    .expect_err("STL + LAS --unit mm --headless-smoke MUST fail closed");
    assert!(matches!(err_las_unit, DesktopError::Usage(_)), "got: {err_las_unit:?}");

    // Even if caller forces BOTH `--cad-unit mm --scan-unit mm` on a metre LAS scan (1000x shrunk!),
    // the >10x scale-mismatch guard catches it BEFORE ICP and NEVER returns green IN TOLERANCE!
    let cad_60_g = import_geometry_file(&cad_60_path, LengthUnit::Mm).expect("cad 60");
    let shrunk_las_g = import_geometry_file(&las_m_path, LengthUnit::Mm).expect("shrunk las");
    let err_scale = compare_scan_to_cad(&cad_60_g, LengthUnit::Mm, &shrunk_las_g, LengthUnit::Mm, false)
        .expect_err("1000x shrunk LAS MUST be refused by >10x scale-mismatch guard");
    assert!(err_scale.to_string().contains("> 10×"), "got: {err_scale}");

    // 2. Codex P1 #1: Explicit `--input` / `--scan` roles MUST NEVER be silently reversed by triangle count!
    let cube_obj_path = repo_fixture("fixtures/io/mesh/obj/cube_quads.obj");
    let tetra_stl = "\
solid tetra
facet normal 0 0 -1
  outer loop
    vertex 0 0 0
    vertex 0 1 0
    vertex 1 0 0
  endloop
endfacet
facet normal 0 -1 0
  outer loop
    vertex 0 0 0
    vertex 1 0 0
    vertex 0 0 1
  endloop
endfacet
facet normal -1 0 0
  outer loop
    vertex 0 0 0
    vertex 0 0 1
    vertex 0 1 0
  endloop
endfacet
facet normal 0.577 0.577 0.577
  outer loop
    vertex 1 0 0
    vertex 0 1 0
    vertex 0 0 1
  endloop
endfacet
endsolid tetra
";
    let tetra_path = dir.path().join("tetra.stl");
    fs::write(&tetra_path, tetra_stl).expect("write tetra");
    let err_roles = dispatch_cli(
        &[
            "open".to_string(),
            "--input".to_string(),
            cube_obj_path.display().to_string(),
            "--scan".to_string(),
            tetra_path.display().to_string(),
            "--unit".to_string(),
            "mm".to_string(),
            "--headless-smoke".to_string(),
            "--out".to_string(),
            dir.path().join("roles.png").display().to_string(),
        ],
        &mut Vec::new(),
    )
    .expect_err("4-face tetra scan fails ICP against cube");
    assert!(
        !err_roles.to_string().contains("Scan 'cube_quads.obj'"),
        "explicit --input/--scan roles MUST NOT reverse cube_quads.obj into Scan! got: {err_roles}"
    );
    // Positive explicit-role test: dense CAD (192 tris) + sparser scan mesh (108 tris) via explicit_roles
    // MUST preserve dense CAD as cad_label and sparser mesh as scan_label (never swap by triangle count!).
    let dense_cad_path = dir.path().join("dense_192.obj");
    let sparse_scan_path = dir.path().join("sparse_108.obj");
    fs::write(&dense_cad_path, build_subdivided_box_obj(60.0, 44.0, 22.0, 4)).expect("write 192-tri cad");
    fs::write(&sparse_scan_path, build_subdivided_box_obj(60.0, 44.0, 22.0, 3)).expect("write 108-tri scan");
    let st_explicit = WindowSessionState::new(WindowConfig {
        input_path: Some(dense_cad_path),
        scan_path: Some(sparse_scan_path),
        explicit_roles: true,
        unit: Some(LengthUnit::Mm),
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("explicit_roles dense CAD + sparse scan");
    let (cmp_exp, _) = st_explicit.active_comparison().expect("explicit comparison");
    assert_eq!(cmp_exp.cad_label, "dense_192.obj", "explicit --input MUST remain CAD even with more triangles");
    assert_eq!(cmp_exp.scan_label, "sparse_108.obj", "explicit --scan MUST remain Scan even with fewer triangles");

    // Positional CLI `open <cad> <scan> --unit mm` MUST ALSO preserve ordered <cad> <scan> roles!
    let err_pos_roles = dispatch_cli(
        &[
            "open".to_string(),
            cube_obj_path.display().to_string(),
            tetra_path.display().to_string(),
            "--unit".to_string(),
            "mm".to_string(),
            "--headless-smoke".to_string(),
            "--out".to_string(),
            dir.path().join("pos_roles.png").display().to_string(),
        ],
        &mut Vec::new(),
    )
    .expect_err("positional cube + tetra fails ICP");
    assert!(
        !err_pos_roles.to_string().contains("Scan 'cube_quads.obj'"),
        "positional CLI <cad> <scan> MUST NOT reverse cube_quads.obj into Scan! got: {err_pos_roles}"
    );

    // Replacement scan mesh dropped onto active dense CAD comparison MUST keep dense CAD as CAD!
    let mut st_rep_mesh = st_explicit;
    let sparser_drop = dir.path().join("replacement_48.obj");
    fs::write(&sparser_drop, build_subdivided_box_obj(60.0, 44.0, 22.0, 2)).expect("write 48-tri replacement");
    st_rep_mesh
        .apply_action(WindowAction::DropFiles { paths: vec![sparser_drop] })
        .expect("drop replacement mesh onto active dense CAD");
    let pv_rep = st_rep_mesh.pending_units_view().expect("replacement mesh enters ConfirmUnits");
    assert_eq!(pv_rep.cad_label, "dense_192.obj", "replacement mesh drop MUST preserve established CAD!");
    assert_eq!(pv_rep.scan_label, "replacement_48.obj", "dropped replacement mesh MUST take Scan role!");

    // WindowAction::StepTolerance from 25.000000000000004 MUST step cleanly to 25.0, then 15.0 (no 1e-9 stall)!
    let mut st_ulp = WindowSessionState::new(WindowConfig {
        tol_um: 25.000000000000004,
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("1-ulp tol studio");
    st_ulp.apply_action(WindowAction::StepTolerance(-1)).expect("step 1-ulp down to 25");
    assert_eq!(st_ulp.tolerance_um(), 25.0, "1-ULP step down must reach 25.0 without 1e-9 stall");
    st_ulp.apply_action(WindowAction::StepTolerance(-1)).expect("step 25 down to 15");
    assert_eq!(st_ulp.tolerance_um(), 15.0, "second tighten step must reach 15.0");

    // Thin-wall BVH occlusion: face at 80.0 mm MUST occlude a target at 80.1 mm (no 0.2% tail exclusion)!
    let sample_bvh = build_stepped_housing_sample().expect("sample bvh");
    // Top plateau of housing is at z = 0.022 m; from eye at z = 0.102 m, surface is 0.0800 m away,
    // target 0.1 mm behind top plateau (z = 0.0219 m) is 0.0801 m away -> MUST be occluded!
    assert!(
        sample_bvh.ray_occluded([0.014, 0.022, 0.102], [0.0, 0.0, -1.0], 0.0801, &[]),
        "surface at 80.0 mm MUST occlude target 0.1 mm behind it at 80.1 mm!"
    );

    // 3. Codex P1 #2: Single-file `--unit mm` preserves spec-metre glTF, AND magic-byte LAS under `.xyz`
    //    extension preserves exact applied_unit (`M`) with 60.0 mm display (NOT 60,000 mm!).
    let off_bytes = b"OFF\n4 4 0\n0 0 0\n0.02 0 0\n0 0.02 0\n0 0 0.02\n3 0 2 1\n3 0 1 3\n3 0 3 2\n3 1 2 3\n";
    let mut off_budget =
        fid_io_reg::Budget::new(fid_io_reg::Principal::Human, &fid_io_reg::LimitRequest::default()).unwrap();
    let off_res = fid_io_mesh::off::read_off_bytes(
        off_bytes,
        LengthUnit::M,
        fid_geo_types::FrameRef::from_bytes([0; 16]),
        &mut off_budget,
    )
    .expect("decode off");
    let (glb_bytes, _) = fid_io_mesh::gltf::write_glb_bytes(
        &off_res.mesh().expect("mesh").mesh,
        &fid_io_mesh::gltf::GltfExportOptions::default(),
    )
    .expect("write glb");
    let glb_path = dir.path().join("part_m.glb");
    fs::write(&glb_path, &glb_bytes).expect("save glb");
    let st_glb = WindowSessionState::new(WindowConfig {
        input_path: Some(glb_path),
        unit: Some(LengthUnit::Mm),
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("open glb with --unit mm");
    assert_eq!(st_glb.session().geometry().applied_unit, LengthUnit::M, "single-file --unit mm must not shrink glTF");
    let glb_span_m = st_glb.session().geometry().bbox_max[0] - st_glb.session().geometry().bbox_min[0];
    assert!((glb_span_m - 0.02).abs() < 1e-6, "glTF X span must stay 0.02 m (not 0.00002 m), got {glb_span_m}");

    // Magic-byte LAS saved with `.xyz` extension!
    let las_as_xyz = dir.path().join("magic_las.xyz");
    fs::write(&las_as_xyz, build_las([0.001, 0.001, 0.001], &[[0, 0, 0], [60, 44, 22]])).expect("write magic las.xyz");
    let st_magic_las = WindowSessionState::new(WindowConfig {
        input_path: Some(cad_60_path.clone()),
        scan_path: Some(las_as_xyz),
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("magic-byte LAS under .xyz enters ConfirmUnits");
    let pv_magic = st_magic_las.pending_units_view().expect("pending magic las");
    assert_eq!((pv_magic.cad_unit, pv_magic.scan_unit), (LengthUnit::Mm, LengthUnit::M));
    assert!(
        (pv_magic.scan_dims_mm[0] - 60.0).abs() < 0.05,
        "magic-byte LAS under .xyz MUST show 60.0 mm (NOT 60,000 mm!), got {:.2}",
        pv_magic.scan_dims_mm[0]
    );

    // 4. Codex P1 #3: Scale-relative BVH ray occlusion on a 0.5 mm, 9,408-triangle micro-box!
    let micro_obj = build_subdivided_box_obj(0.5, 0.5, 0.5, 28); // 9,408 tris, edge 17.8 um, |e1 x e2| = 3.19e-10!
    let micro_cad = import_geometry_bytes_with_explicit_unit(
        "micro_0_5mm.obj",
        Path::new("micro_0_5mm.obj"),
        micro_obj.as_bytes(),
        Some(LengthUnit::Mm),
    )
    .expect("micro obj");
    let mut micro_scan_lines = vec!["X(mm),Y(mm),Z(mm)".to_string()];
    for i in 1..=3 {
        for j in 1..=3 {
            let a = 0.5 * (i as f64 / 4.0);
            let b = 0.5 * (j as f64 / 4.0);
            micro_scan_lines.push(format!("{a:.6},{b:.6},0.0"));
            micro_scan_lines.push(format!("{a:.6},{b:.6},0.5"));
            micro_scan_lines.push(format!("{a:.6},0.0,{b:.6}"));
            micro_scan_lines.push(format!("{a:.6},0.5,{b:.6}"));
            micro_scan_lines.push(format!("0.0,{a:.6},{b:.6}"));
            micro_scan_lines.push(format!("0.5,{a:.6},{b:.6}"));
        }
    }
    let micro_scan = import_geometry_bytes_with_explicit_unit(
        "micro_scan.csv",
        Path::new("micro_scan.csv"),
        micro_scan_lines.join("\n").as_bytes(),
        None,
    )
    .expect("micro scan");
    let micro_cmp =
        compare_scan_to_cad(&micro_cad, LengthUnit::Mm, &micro_scan, LengthUnit::Mm, false).expect("micro compare");
    assert_eq!(micro_cmp.cad_triangles_m.len(), 9_408);
    assert!(
        micro_cmp.ray_occluded([0.00025, 0.00025, 0.002], [0.0, 0.0, -1.0], 0.002, &[]),
        "scale-relative BVH MUST occlude back face of 0.5 mm 9,408-tri micro-box!"
    );
    assert!(
        !micro_cmp.ray_occluded([0.00025, 0.00025, 0.002], [0.0, 0.0, -1.0], 0.0015, &[]),
        "ray stopping at front face of 0.5 mm micro-box must NOT self-occlude"
    );

    // 5. Codex P1 #4: Clipped defects clear focus AND paint zero floating lime reticle over remaining geometry!
    let mut st_clip = WindowSessionState::new(WindowConfig {
        width: 1280,
        height: 800,
        theme: ThemeId::Dark,
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("clip focus studio");
    st_clip.apply_action(WindowAction::FocusWorst).expect("focus pt21");
    assert!(st_clip.focused_point_idx().is_some());
    st_clip.apply_action(WindowAction::AdjustZClip { delta: -0.30 }).expect("clip top plateau away");
    assert!(st_clip.focused_point_idx().is_none(), "AdjustZClip MUST clear focus when focused point is clipped!");
    let clipped_rgba = st_clip.render_composited_frame().expect("render clipped").to_vec();
    let accent = championship_tokens(ThemeId::Dark).accent;
    // Center region around (640, 400) where Pt #21 was centered MUST have zero lime reticle pixels!
    let mut reticle_px = 0usize;
    for py in 380..=420 {
        for px in 620..=660 {
            if clipped_rgba[py * 1280 + px] == accent {
                reticle_px += 1;
            }
        }
    }
    assert_eq!(reticle_px, 0, "clipped worst defect MUST NOT paint a floating lime reticle!");

    // 6. Codex P1 #5: Shop Floor at 1280x800 @ 2.0x keeps ALL primary controls (>= 96px / 48lp), zero overlaps,
    //    AND unobstructed FocusWorst center (640, 400)!
    let mut st_fl = WindowSessionState::new(WindowConfig {
        width: 1280,
        height: 800,
        scale_factor: 2.0,
        theme: ThemeId::Floor,
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("floor 1280x800@2x");
    st_fl.apply_action(WindowAction::FocusWorst).expect("focus worst");
    st_fl.render_composited_frame().expect("render floor 2x");
    let hbs = st_fl.last_hitboxes();
    for req in [
        HudClickAction::SetStage(CompareStage::Before),
        HudClickAction::SetStage(CompareStage::After),
        HudClickAction::StepTolerance(-1),
        HudClickAction::StepTolerance(1),
        HudClickAction::CaptureScreenshot,
        HudClickAction::ExportShareHtml,
        HudClickAction::FocusWorst,
        HudClickAction::ToggleHelp,
    ] {
        assert!(
            hbs.iter().any(|h| h.action == req),
            "Shop Floor 1280x800@2x MUST retain required control {req:?}! hitboxes: {:?}",
            hbs.iter().map(|h| &h.label).collect::<Vec<_>>()
        );
    }
    for (i, a) in hbs.iter().enumerate() {
        assert!(a.rect.h >= 96, "Floor 2x button '{}' height {} < 96 (48lp)", a.label, a.rect.h);
        for b in &hbs[i + 1..] {
            assert!(!a.rect.intersects(&b.rect), "Floor 2x overlapping hitboxes '{}' vs '{}'", a.label, b.label);
        }
    }
    assert!(
        !st_fl.last_occupied().iter().any(|r| r.contains(640, 400)),
        "Floor 1280x800@2x MUST leave FocusWorst center (640, 400) unobstructed!"
    );

    // 7. P2 Regressions: 1-ULP tolerance stepping, fail-closed renderer tol, and post-cancel two-file pairing!
    assert_eq!(
        step_tolerance_um(25.000000000000004, -1),
        25.0,
        "tightening from 1 ULP above 25 um MUST step to 25 um, not skip to 15 um!"
    );
    let sample = build_stepped_housing_sample().expect("sample");
    let bad_tol_scene = build_comparison_scene_scaled(&sample, CompareStage::After, f64::NAN, 1);
    let ruby_lin = fid_desktop_host::srgb_to_linear_rgb([0.88, 0.14, 0.20]);
    assert_eq!(
        bad_tol_scene.points[0].1[0].colour, ruby_lin,
        "direct renderer with NaN tolerance MUST fail closed to ruby (never green)!"
    );

    // Cancelling a 2-file CLI launch and dropping a scan later MUST pair with the displayed CAD!
    let mut st_cli_cancel = WindowSessionState::new(WindowConfig {
        input_path: Some(cad_60_path),
        scan_path: Some(las_m_path.clone()),
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("2-file cli confirm");
    assert!(st_cli_cancel.is_confirming_units());
    st_cli_cancel.apply_action(WindowAction::CancelPending).expect("cancel 2-file cli confirm");
    assert!(!st_cli_cancel.is_confirming_units());
    st_cli_cancel.apply_action(WindowAction::DropFiles { paths: vec![las_m_path] }).expect("drop scan after cancel");
    assert!(
        st_cli_cancel.is_confirming_units(),
        "dropping a scan after cancelling a 2-file launch MUST pair with the displayed CAD!"
    );
}

#[test]
fn wave3_slice2_html_share_fast_drag_partial_scale_and_ux_polishes() {
    let _gpu = lock_gpu_test();
    let dir = TempDirGuard::new("wave3-slice2");

    // 1. Offline 1-click 3D HTML Share (hotkey E + button + CLI --out-html + non-overwriting auto path)
    let mut st = WindowSessionState::new(WindowConfig {
        width: 1280,
        height: 800,
        theme: ThemeId::Dark,
        screenshot_dir: dir.path().to_path_buf(),
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("slice2 studio");
    st.render_composited_frame().expect("render initial");
    assert!(
        st.last_hitboxes().iter().any(|h| h.action == HudClickAction::ExportShareHtml),
        "Control strip MUST expose clickable HTML (E) share button"
    );
    let html_p1 = st
        .apply_action(WindowAction::ExportShareHtml { out_path: None })
        .expect("export html #1")
        .expect("html path #1");
    let html_p2 = st
        .apply_action(WindowAction::ExportShareHtml { out_path: None })
        .expect("export html #2")
        .expect("html path #2");
    assert!(html_p1.exists() && html_p2.exists(), "both HTML exports must exist");
    assert_ne!(html_p1, html_p2, "repeated HTML exports must never silently overwrite");
    let html_text = fs::read_to_string(&html_p1).expect("read html");
    assert!(html_text.starts_with("<!doctype html>"), "must emit valid HTML5 document");
    assert!(html_text.contains("OUT OF TOLERANCE"), "must embed live verdict");
    assert!(html_text.contains("SAMPLE DATA"), "sample export must carry SAMPLE DATA watermark");
    assert!(html_text.contains("+0.0300 mm"), "must include deterministic worst point deviation");
    assert!(html_text.contains("mm-share-3d/v2"), "must embed versioned scene payload schema");
    for id in ["b-before", "b-after", "b-worst", "clip", "b-png", "b-copy", "cv", "mm-scene-data"] {
        assert!(html_text.contains(id), "interactive HTML share missing control id '{id}'");
    }
    assert!(
        !html_text.contains("http://") && !html_text.contains("https://"),
        "offline 3D HTML share must contain ZERO external URLs"
    );
    assert!(
        !html_text.contains("innerHTML"),
        "offline 3D HTML share must NEVER use innerHTML (strict DOM/textContent safety)"
    );

    // 1b. CLI `--headless-smoke --out-html` + `run_headless_window_smoke_with_html`
    let smoke_png = dir.path().join("smoke.png");
    let smoke_html = dir.path().join("smoke-report.html");
    let smoke_rep = run_headless_window_smoke_with_html(
        WindowConfig { width: 960, height: 600, force_software: true, ..WindowConfig::default() },
        &smoke_png,
        Some(&smoke_html),
    )
    .expect("headless smoke with html");
    assert!(smoke_png.exists() && smoke_html.exists());
    assert_eq!(smoke_rep.html_path.as_deref(), Some(smoke_html.as_path()));
    assert!(
        smoke_rep.html_digest.as_ref().is_some_and(|d| d.to_string().starts_with("sha256:")),
        "HTML smoke report must return deterministic sha256 digest"
    );
    let cli_png = dir.path().join("cli-smoke.png");
    let cli_html = dir.path().join("cli-smoke.html");
    let cli_args = vec![
        "open".to_string(),
        "--headless-smoke".to_string(),
        "--software".to_string(),
        "--size".to_string(),
        "640x400".to_string(),
        "--out".to_string(),
        cli_png.display().to_string(),
        "--out-html".to_string(),
        cli_html.display().to_string(),
        "--json".to_string(),
    ];
    let mut cli_buf = Vec::new();
    dispatch_cli(&cli_args, &mut cli_buf).expect("cli headless smoke with --out-html");
    let cli_out = String::from_utf8(cli_buf).expect("utf8 cli json");
    assert!(cli_html.exists(), "CLI --out-html must write standalone 3D HTML");
    assert!(cli_out.contains("\"html_digest\":\"sha256:"), "CLI JSON must include html_digest: {cli_out}");

    // 1c. Hostile XSS filename MUST be safely escaped in both HTML and embedded JSON script tag
    let mut hostile_cmp = build_stepped_housing_sample().expect("sample");
    let hostile_name = "</script><img src=x onerror=alert(1)>&\"'".to_string();
    hostile_cmp.cad_label = hostile_name.clone();
    hostile_cmp.scan_label = hostile_name;
    let hostile_sum = hostile_cmp.summarize(CompareStage::After, 25.0);
    let hostile_cam = OrbitCamera::from_geometry(st.session().geometry(), ViewPreset::Iso);
    let hostile_out = build_comparison_share_html(&hostile_cmp, &hostile_sum, &hostile_cam).expect("hostile html");
    let body = &hostile_out.html;
    assert!(!body.contains("<img src=x onerror"), "hostile HTML tags must NEVER appear unescaped in exported 3D HTML");
    assert!(!body.contains("</script><img"), "script closing tag must NEVER break out of embedded JSON <script> block");
    assert!(
        body.contains("\\u003c/script\\u003e"),
        "embedded JSON script must escape '<' and '>' as \\u003c / \\u003e"
    );

    // 2. HiDPI 2560x1600 @ 2.0x fast-drag half-res 3D -> native full-res HUD -> automatic full-res settle
    let mut st_hi = WindowSessionState::new(WindowConfig {
        width: 2560,
        height: 1600,
        scale_factor: 2.0,
        theme: ThemeId::Dark,
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("hidpi studio");
    st_hi.render_composited_frame().expect("settled initial");
    assert_eq!(st_hi.last_raw_dims(), (2560, 1600), "settled HiDPI frame must render full 2560x1600");
    st_hi.apply_action(WindowAction::SetInteracting(true)).expect("start drag");
    st_hi.apply_action(WindowAction::OrbitDrag { dx: 18.0, dy: -8.0 }).expect("drag orbit");
    let drag_len = st_hi.render_composited_frame().expect("render drag").len();
    assert_eq!(drag_len, 2560 * 1600, "composited HiDPI drag frame MUST stay full 2560x1600 native resolution");
    assert_eq!(
        st_hi.last_raw_dims(),
        (1280, 800),
        "HiDPI (>1.2M px) active drag MUST render 3D at half-res (1280x800) with native 2x HUD"
    );
    st_hi.apply_action(WindowAction::SetInteracting(false)).expect("end drag");
    assert!(st_hi.is_dirty(), "ending drag MUST mark scene dirty so full-res + SSAO settles automatically");
    st_hi.render_composited_frame().expect("render settled");
    assert_eq!(st_hi.last_raw_dims(), (2560, 1600), "post-drag settle MUST restore full 2560x1600 + SSAO");

    // 3. FocusWorst (W) MUST auto-clear active Z-clip when worst point is clipped away
    let mut st_w = WindowSessionState::new(WindowConfig {
        width: 1280,
        height: 800,
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("zclip focus studio");
    st_w.apply_action(WindowAction::AdjustZClip { delta: -0.35 }).expect("clip top plateau");
    assert!(st_w.camera().z_clip_frac < 0.8);
    st_w.apply_action(WindowAction::FocusWorst).expect("W must clear clip and focus Pt #21");
    assert!(
        (st_w.camera().z_clip_frac - 1.0).abs() < 1e-9,
        "FocusWorst MUST reset active Z-clip when it hides the worst defect"
    );
    assert!(st_w.focused_point_idx().is_some(), "FocusWorst must focus the unclipped worst defect");
    assert!(
        st_w.toast_text().is_some_and(|t| t.contains("Cleared section clip")),
        "FocusWorst must notify user when auto-clearing Z-clip; toast: {:?}",
        st_w.toast_text()
    );

    // 4. Partial-scan scale override: 600 mm CAD + 40 mm local patch fails closed by default,
    //    exposes explicit ConfirmPartialScan button, and succeeds when confirmed — while >10x LARGER
    //    scans remain 100% blocked even with allow_partial_scale=true!
    let cad_600 = build_subdivided_box_obj(600.0, 600.0, 600.0, 2);
    let cad_600_path = dir.path().join("big_cad_600mm.obj");
    fs::write(&cad_600_path, &cad_600).expect("write 600mm obj");
    // Real 6-DOF local corner scan patch (3 orthogonal faces meeting at (600, 600, 600),
    // ~52 mm diagonal < 103.9 mm = cad_diag/10, with +20 um crown on top face).
    let mut patch_lines = vec!["X(mm),Y(mm),Z(mm)".to_string()];
    for i in 0..4 {
        for j in 0..4 {
            let a = 566.0 + i as f64 * 10.0;
            let b = 566.0 + j as f64 * 10.0;
            patch_lines.push(format!("{a:.3},{b:.3},600.020")); // +Z top face (+20 um)
            patch_lines.push(format!("600.000,{a:.3},{b:.3}")); // +X face (0 um)
            patch_lines.push(format!("{a:.3},600.000,{b:.3}")); // +Y face (0 um)
        }
    }
    let patch_path = dir.path().join("local_patch_40mm.csv");
    fs::write(&patch_path, patch_lines.join("\n")).expect("write local patch csv");

    let cad_geom = import_geometry_file(&cad_600_path, LengthUnit::Mm).expect("import 600mm cad");
    let patch_geom = import_geometry_file(&patch_path, LengthUnit::Mm).expect("import 40mm patch");
    assert!(
        compare_scan_to_cad(&cad_geom, LengthUnit::Mm, &patch_geom, LengthUnit::Mm, false).is_err(),
        "default compare_scan_to_cad MUST remain fail-closed when scan_diag * 10 < cad_diag"
    );
    let partial_cmp = compare_scan_to_cad_with_options(
        &cad_geom,
        LengthUnit::Mm,
        &patch_geom,
        LengthUnit::Mm,
        false,
        CompareOptions { allow_partial_scale: true },
    )
    .expect("explicit allow_partial_scale=true MUST allow valid smaller local scan patch");
    assert_eq!(partial_cmp.points.len(), 48);
    assert!(partial_cmp.is_partial_scan, "partial scan comparison MUST carry is_partial_scan=true");
    let partial_sum = partial_cmp.summarize(CompareStage::After, 25.0);
    assert!(partial_sum.is_partial_scan, "partial scan summary MUST carry is_partial_scan=true");
    assert_eq!(
        partial_sum.verdict,
        VerdictKind::PartialCoverage,
        "passing partial scan MUST NEVER report unqualified green IN TOLERANCE!"
    );
    let partial_worst_um = partial_sum.worst_dev_mm.expect("partial worst").abs() * 1000.0;
    assert!(
        partial_worst_um <= 25.0,
        "partial 3-face corner patch (+20 um top face, 0 um side faces) should align cleanly within 25 um, got {partial_worst_um:.2}"
    );
    // 1000x m/mm unit error MUST be refused even when allow_partial_scale=true!
    let mut unit_err_lines = vec!["X(mm),Y(mm),Z(mm)".to_string()];
    for i in 0..4 {
        for j in 0..4 {
            let a = 0.566 + i as f64 * 0.01;
            let b = 0.566 + j as f64 * 0.01;
            unit_err_lines.push(format!("{a:.4},{b:.4},0.600"));
            unit_err_lines.push(format!("0.600,{a:.4},{b:.4}"));
            unit_err_lines.push(format!("{a:.4},0.600,{b:.4}"));
        }
    }
    let unit_err_path = dir.path().join("unit_err_1000x.csv");
    fs::write(&unit_err_path, unit_err_lines.join("\n")).expect("write 1000x unit error csv");
    let unit_err_geom = import_geometry_file(&unit_err_path, LengthUnit::Mm).expect("import 1000x csv");
    assert!(
        compare_scan_to_cad_with_options(
            &cad_geom,
            LengthUnit::Mm,
            &unit_err_geom,
            LengthUnit::Mm,
            false,
            CompareOptions { allow_partial_scale: true },
        )
        .is_err(),
        "1000x m/mm unit mismatch (> MAX_PARTIAL_SCALE_RATIO) MUST fail closed even with allow_partial_scale=true!"
    );
    let st_1000x = WindowSessionState::new(WindowConfig {
        input_path: Some(cad_600_path.clone()),
        scan_path: Some(unit_err_path),
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("1000x confirm modal");
    assert!(
        st_1000x.pending_units_view().is_some_and(|v| !v.partial_scale_offered),
        "1000x m/mm mismatch MUST NOT offer the Partial Scan override button!"
    );

    // Conversely, a scan >10x LARGER than CAD MUST NEVER pass even with allow_partial_scale=true!
    let mut giant_lines = vec!["X(mm),Y(mm),Z(mm)".to_string()];
    for i in 0..5 {
        for j in 0..5 {
            giant_lines.push(format!("{:.1},{:.1},0.0", i as f64 * 3000.0, j as f64 * 3000.0));
        }
    }
    let giant_geom = import_geometry_bytes_with_explicit_unit(
        "giant_12000mm.csv",
        Path::new("giant_12000mm.csv"),
        giant_lines.join("\n").as_bytes(),
        None,
    )
    .expect("import giant scan");
    assert!(
        compare_scan_to_cad_with_options(
            &cad_geom,
            LengthUnit::Mm,
            &giant_geom,
            LengthUnit::Mm,
            false,
            CompareOptions { allow_partial_scale: true },
        )
        .is_err(),
        "scan >10x LARGER than CAD MUST fail closed even when allow_partial_scale=true!"
    );

    // Interactive ConfirmUnits modal exposes ConfirmPartialScan ONLY for smaller partial patches!
    let mut st_partial = WindowSessionState::new(WindowConfig {
        input_path: Some(cad_600_path.clone()),
        scan_path: Some(patch_path.clone()),
        width: 1280,
        height: 800,
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("partial confirm modal");
    assert!(st_partial.is_confirming_units());
    assert!(
        st_partial.pending_units_view().is_some_and(|v| v.partial_scale_offered),
        "smaller partial patch should offer explicit partial-scan override in ConfirmUnits"
    );
    st_partial.render_composited_frame().expect("render confirm modal");
    assert!(
        st_partial.last_hitboxes().iter().any(|h| h.action == HudClickAction::ConfirmPartialScan),
        "ConfirmUnits modal must expose clickable ConfirmPartialScan button when partial_scale_offered"
    );
    st_partial.apply_action(WindowAction::ConfirmPartialScan).expect("confirm partial scan");
    assert!(st_partial.active_comparison().is_some(), "confirmed partial scan action must produce active comparison");

    // 5. Smart positional CLI roles: `[scan.csv, cad.obj]` auto-assigns mesh as CAD, while
    //    ordered `[mesh_a.obj, mesh_b.obj]` preserves user-specified `<cad> <scan>` order!
    let mesh_a = dir.path().join("cad_a.obj");
    let mesh_b = dir.path().join("scan_b.obj");
    fs::write(&mesh_a, build_subdivided_box_obj(60.0, 44.0, 22.0, 1)).expect("write mesh a");
    fs::write(&mesh_b, build_subdivided_box_obj(60.0, 44.0, 22.0, 1)).expect("write mesh b");
    let mut cloud_lines = vec!["X(mm),Y(mm),Z(mm)".to_string()];
    for i in 0..5 {
        for j in 0..5 {
            cloud_lines.push(format!("{:.2},{:.2},22.000", 10.0 + i as f64 * 10.0, 10.0 + j as f64 * 6.0));
        }
    }
    let cloud_path = dir.path().join("scan_pts.csv");
    fs::write(&cloud_path, cloud_lines.join("\n")).expect("write cloud csv");

    // Positional OS icon-drop: [cloud.csv, mesh.obj] -> mesh MUST become CAD!
    let st_icon_drop = WindowSessionState::new(WindowConfig {
        input_path: Some(cloud_path),
        scan_path: Some(mesh_a.clone()),
        positional_pair: true,
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("icon drop cloud + mesh");
    let pv_icon = st_icon_drop.pending_units_view().expect("pending icon drop");
    assert_eq!(pv_icon.cad_label, "cad_a.obj", "positional [cloud, mesh] MUST assign mesh as CAD");
    assert_eq!(pv_icon.scan_label, "scan_pts.csv", "positional [cloud, mesh] MUST assign cloud as Scan");

    // Positional mesh+mesh: [mesh_a.obj, mesh_b.obj] -> MUST preserve ordered <cad> <scan>!
    let st_mesh_pair = WindowSessionState::new(WindowConfig {
        input_path: Some(mesh_a),
        scan_path: Some(mesh_b),
        positional_pair: true,
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("positional mesh + mesh");
    let pv_pair = st_mesh_pair.pending_units_view().expect("pending mesh pair");
    assert_eq!(pv_pair.cad_label, "cad_a.obj", "positional [mesh_a, mesh_b] MUST preserve first as CAD");
    assert_eq!(pv_pair.scan_label, "scan_b.obj", "positional [mesh_a, mesh_b] MUST preserve second as Scan");

    // 6. Round 2 P0/P1 Gates (Claude Opus 5.6 + GPT-6.3 Astra):
    // 6a. Help modal clears underlying ConfirmUnits/PartialScan hitboxes -> zero click-through!
    let mut st_help = WindowSessionState::new(WindowConfig {
        input_path: Some(cad_600_path.clone()),
        scan_path: Some(patch_path.clone()),
        width: 1280,
        height: 800,
        scale_factor: 2.0,
        theme: ThemeId::Floor,
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("floor 2x partial confirm");
    st_help.render_composited_frame().expect("render floor 2x confirm");
    let part_hb = st_help
        .last_hitboxes()
        .iter()
        .find(|h| h.action == HudClickAction::ConfirmPartialScan)
        .expect("ConfirmPartialScan hitbox")
        .clone();
    assert!(
        part_hb.rect.y + part_hb.rect.h <= 800 - 112,
        "1280x800@2x Floor ConfirmPartialScan button (bottom={}) MUST NOT overlap bottom bar (y=688)!",
        part_hb.rect.y + part_hb.rect.h
    );
    assert!(part_hb.rect.h >= 96, "Floor 2x ConfirmPartialScan height {} < 96", part_hb.rect.h);
    // Open Help overlay -> underlying hitboxes MUST be empty and clicking over PartialScan only closes Help!
    st_help.apply_action(WindowAction::ToggleHelp).expect("open help");
    st_help.render_composited_frame().expect("render help over confirm");
    assert!(st_help.last_hitboxes().is_empty(), "Help overlay MUST clear underlying hitboxes against click-through");
    st_help
        .apply_action(WindowAction::ClickAt {
            x: f64::from(part_hb.rect.x + part_hb.rect.w / 2),
            y: f64::from(part_hb.rect.y + part_hb.rect.h / 2),
        })
        .expect("click over help");
    assert!(!st_help.is_help_visible(), "clicking Help dismisses Help");
    assert!(st_help.is_confirming_units(), "clicking Help MUST NOT trigger ConfirmPartialScan behind it!");

    // 6b. 1366x768 @ 2.0x Floor retains ALL primary controls including Theme, HTML (E), PNG (S), +/-!
    let mut st_1366 = WindowSessionState::new(WindowConfig {
        width: 1366,
        height: 768,
        scale_factor: 2.0,
        theme: ThemeId::Floor,
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("floor 1366x768@2x");
    st_1366.render_composited_frame().expect("render 1366x768@2x");
    for req in [
        HudClickAction::SetStage(CompareStage::Before),
        HudClickAction::SetStage(CompareStage::After),
        HudClickAction::StepTolerance(-1),
        HudClickAction::StepTolerance(1),
        HudClickAction::CaptureScreenshot,
        HudClickAction::ExportShareHtml,
        HudClickAction::CycleTheme,
        HudClickAction::FocusWorst,
        HudClickAction::ToggleHelp,
    ] {
        assert!(
            st_1366.last_hitboxes().iter().any(|h| h.action == req),
            "1366x768@2x Floor MUST retain primary control {req:?}!"
        );
    }

    // 6c. HTML exported while viewing Before still embeds After worstIdx/counts and hides counts initially!
    let sample_cmp = build_stepped_housing_sample().expect("sample");
    let before_sum = sample_cmp.summarize(CompareStage::Before, 25.0);
    let after_sum = sample_cmp.summarize(CompareStage::After, 25.0);
    let before_html = build_comparison_share_html(
        &sample_cmp,
        &before_sum,
        &OrbitCamera::from_bounds(sample_cmp.bbox_min, sample_cmp.bbox_max, ViewPreset::Iso),
    )
    .expect("before html");
    assert!(before_html.html.contains("NOT LINED UP YET"), "Before export starts with NOT LINED UP YET");
    assert!(before_html.html.contains("counts is-hidden"), "Before export hides After counts initially");
    assert!(before_html.html.contains("scale is-hidden"), "Before export hides After scale initially");
    assert!(before_html.html.contains("\"after\":{\"badge\":\"OUT OF TOLERANCE\""), "Before export embeds After stage");
    assert!(
        before_html.html.contains(&format!("\"worstIdx\":{}", after_sum.worst_idx.expect("after worst"))),
        "Before export MUST use After-stage worstIdx, never raw Before worstIdx!"
    );
    // Partial scan HTML carries PARTIAL SCAN badge & partialScan:true, never IN TOLERANCE!
    let partial_html = build_comparison_share_html(
        &partial_cmp,
        &partial_sum,
        &OrbitCamera::from_bounds(partial_cmp.bbox_min, partial_cmp.bbox_max, ViewPreset::Iso),
    )
    .expect("partial html");
    assert!(partial_html.html.contains("PARTIAL COVERAGE"));
    assert!(partial_html.html.contains("PARTIAL SCAN"));
    assert!(partial_html.html.contains("\"partialScan\":true"));
    assert!(!partial_html.html.contains(">IN TOLERANCE<"));

    // 6d. Output path collision guard & --out-html without --headless-smoke refusal!
    let col_png = dir.path().join("same_dest.out");
    let col_err = run_headless_window_smoke_with_html(
        WindowConfig { width: 320, height: 240, force_software: true, ..WindowConfig::default() },
        &col_png,
        Some(&col_png),
    )
    .expect_err("colliding --out and --out-html MUST fail closed");
    assert!(col_err.to_string().contains("collides"), "collision error: {col_err}");
    assert!(!col_png.exists(), "colliding output must write ZERO files");

    let clobber_err = run_headless_window_smoke_with_html(
        WindowConfig {
            input_path: Some(cad_600_path.clone()),
            width: 320,
            height: 240,
            force_software: true,
            ..WindowConfig::default()
        },
        &dir.path().join("ok.png"),
        Some(&cad_600_path),
    )
    .expect_err("--out-html targeting input CAD file MUST fail closed");
    assert!(clobber_err.to_string().contains("collides"), "input clobber error: {clobber_err}");

    let no_smoke_err = dispatch_cli(
        &["open".to_string(), "--out-html".to_string(), dir.path().join("x.html").display().to_string()],
        &mut Vec::new(),
    )
    .expect_err("--out-html without --headless-smoke MUST return explicit usage error");
    assert!(no_smoke_err.to_string().contains("--headless-smoke"), "unexpected error: {no_smoke_err}");

    // 6e. Pressing S (CaptureScreenshot) mid-HiDPI-drag MUST force full native 2560x1600 render!
    let mut st_drag_cap = WindowSessionState::new(WindowConfig {
        width: 2560,
        height: 1600,
        scale_factor: 2.0,
        screenshot_dir: dir.path().to_path_buf(),
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("drag capture studio");
    st_drag_cap.apply_action(WindowAction::SetInteracting(true)).expect("start drag");
    st_drag_cap.render_composited_frame().expect("half-res drag frame");
    assert_eq!(st_drag_cap.last_raw_dims(), (1280, 800), "active drag renders half-res");
    let cap_png = dir.path().join("mid-drag-capture.png");
    st_drag_cap
        .apply_action(WindowAction::CaptureScreenshot { out_path: Some(cap_png.clone()) })
        .expect("capture mid-drag");
    assert!(cap_png.exists());
    assert_eq!(
        st_drag_cap.last_raw_dims(),
        (2560, 1600),
        "CaptureScreenshot mid-drag MUST force full native 2560x1600 + SSAO before encoding PNG!"
    );

    // 7. Round 3 Adversarial Gates (Claude Opus 5.6 + GPT-6.3 Astra):
    // 7a. Error banner at 1366x768 @ 2.0x Floor MUST NOT overlap ConfirmPartialScan button!
    let mut st_err_floor = WindowSessionState::new(WindowConfig {
        input_path: Some(cad_600_path.clone()),
        scan_path: Some(patch_path.clone()),
        width: 1366,
        height: 768,
        scale_factor: 2.0,
        theme: ThemeId::Floor,
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("1366x768@2x error banner test");
    // Trigger normal Compare -> fails scale guard and shows 2-line error banner while staying in ConfirmUnits!
    let _ = st_err_floor.apply_action(WindowAction::ConfirmPendingCompare);
    assert!(st_err_floor.error_banner().is_some(), "default compare on 600mm vs 52mm must show error banner");
    st_err_floor.render_composited_frame().expect("render 1366x768@2x with error banner");
    let err_part_hb = st_err_floor
        .last_hitboxes()
        .iter()
        .find(|h| h.action == HudClickAction::ConfirmPartialScan)
        .expect("ConfirmPartialScan MUST remain unobstructed & clickable when error banner is shown!");
    let err_rect = st_err_floor.last_occupied().last().copied().unwrap_or(err_part_hb.rect);
    assert!(
        !st_err_floor.last_occupied().iter().any(|o| o.intersects(&err_part_hb.rect) && o.x > 600),
        "error banner ({err_rect:?}) MUST sit to the right without overlapping ConfirmPartialScan ({:?})!",
        err_part_hb.rect
    );

    // 7b. Thin high-aspect-ratio 1000x5x5 mm rod (>24,000 tris) MUST simplify to a NON-EMPTY watertight proxy!
    let thin_obj = build_subdivided_box_obj(1000.0, 5.0, 5.0, 46); // 6 * 2 * 46^2 = 25,392 tris (> MAX_SHARE_TRIS)
    let thin_geom = import_geometry_bytes_with_explicit_unit(
        "thin_rod_1000x5x5.obj",
        Path::new("thin_rod_1000x5x5.obj"),
        thin_obj.as_bytes(),
        Some(LengthUnit::Mm),
    )
    .expect("import thin rod");
    assert!(thin_geom.triangles_m.len() > MAX_SHARE_TRIS);
    let thin_html = build_single_share_html(&thin_geom, &OrbitCamera::from_geometry(&thin_geom, ViewPreset::Iso), None)
        .expect("axis-aligned thin rod html");
    assert!(
        thin_html.exported_tris > 100 && thin_html.exported_tris <= MAX_SHARE_TRIS,
        "PCA-OBB simplification MUST preserve thin 1000x5x5 rod geometry (got {} tris of {})!",
        thin_html.exported_tris,
        thin_html.total_tris
    );
    assert!(
        thin_html.html.contains("Simplified display proxy:"),
        "single-part simplified HTML MUST disclose proxy triangle count"
    );

    // 7b2. 45-degree rotated thin 1000x5x5 mm rod (>24,000 tris) MUST ALSO produce a watertight
    //      0-nonmanifold-edge proxy (verifying PCA-OBB orientation invariance)!
    let cos45 = std::f64::consts::FRAC_1_SQRT_2;
    let mut rot_obj = String::with_capacity(thin_obj.len());
    for line in thin_obj.lines() {
        if let Some(rest) = line.strip_prefix("v ") {
            let parts: Vec<f64> = rest.split_whitespace().filter_map(|s| s.parse::<f64>().ok()).collect();
            let (x, y, z) = (parts[0], parts[1], parts[2]);
            let rx = x * cos45 - y * cos45;
            let ry = x * cos45 + y * cos45;
            rot_obj.push_str(&format!("v {rx:.6} {ry:.6} {z:.6}\n"));
        } else {
            rot_obj.push_str(line);
            rot_obj.push('\n');
        }
    }
    let rot_geom = import_geometry_bytes_with_explicit_unit(
        "thin_rod_rot45.obj",
        Path::new("thin_rod_rot45.obj"),
        rot_obj.as_bytes(),
        Some(LengthUnit::Mm),
    )
    .expect("import rotated thin rod");
    assert!(rot_geom.triangles_m.len() > MAX_SHARE_TRIS);
    let rot_html = build_single_share_html(&rot_geom, &OrbitCamera::from_geometry(&rot_geom, ViewPreset::Iso), None)
        .expect("45-deg rotated thin rod MUST simplify cleanly to watertight 0-nonmanifold proxy!");
    assert!(
        rot_html.exported_tris > 15_000 && rot_html.exported_tris <= MAX_SHARE_TRIS,
        "45-deg rotated 1000x5x5 rod MUST retain full watertight silhouette (got {} tris)!",
        rot_html.exported_tris
    );

    // 7b3. Claude's 58,800-tri subdivided 50 mm cube + Codex's 26,624-tri stepped shaft with Ø1 mm neck
    //      (both 0.5 mm and 20 mm neck lengths) MUST all simplify via QEM link-condition collapse to
    //      <= 24,000 tris with 0 boundary edges, 0 non-manifold edges, 0 pinch vertices, and 1 component!
    let cube58k_obj = build_subdivided_box_obj(50.0, 50.0, 50.0, 70); // 6 * 2 * 70^2 = 58,800 tris
    let cube58k = import_geometry_bytes_with_explicit_unit(
        "cube_58k.obj",
        Path::new("cube_58k.obj"),
        cube58k_obj.as_bytes(),
        Some(LengthUnit::Mm),
    )
    .expect("import 58k cube");
    assert_eq!(cube58k.triangles_m.len(), 58_800);
    let cube58k_html = build_single_share_html(&cube58k, &OrbitCamera::from_geometry(&cube58k, ViewPreset::Iso), None)
        .expect("58,800-tri subdivided cube MUST simplify cleanly to watertight manifold proxy!");
    assert!(cube58k_html.exported_tris > 10_000 && cube58k_html.exported_tris <= MAX_SHARE_TRIS);

    for &neck_len_mm in &[0.5_f64, 20.0_f64] {
        // Exact Codex reproducer: 128 circumferential segments, two Ø100×50 mm ends, 5 mm tapers, Ø1 mm neck
        let segs = 128usize;
        let mut rings: Vec<(f64, f64)> = Vec::new(); // (z_mm, radius_mm)
        for i in 0..=40 {
            rings.push((50.0 * (i as f64) / 40.0, 50.0));
        }
        for i in 1..=10 {
            let t = i as f64 / 10.0;
            rings.push((50.0 + 5.0 * t, 50.0 * (1.0 - t) + 0.5 * t));
        }
        for i in 1..=4 {
            let t = i as f64 / 4.0;
            rings.push((55.0 + neck_len_mm * t, 0.5));
        }
        let z_t2 = 55.0 + neck_len_mm;
        for i in 1..=10 {
            let t = i as f64 / 10.0;
            rings.push((z_t2 + 5.0 * t, 0.5 * (1.0 - t) + 50.0 * t));
        }
        let z_end = z_t2 + 5.0;
        for i in 1..=40 {
            rings.push((z_end + 50.0 * (i as f64) / 40.0, 50.0));
        }
        let mut shaft_obj = String::with_capacity(1_200_000);
        // Bottom cap center (v 1) and top cap center (v 2)
        shaft_obj.push_str("v 0.000000 0.000000 0.000000\n");
        shaft_obj.push_str(&format!("v 0.000000 0.000000 {:.6}\n", z_end + 50.0));
        for &(z, r) in &rings {
            for s in 0..segs {
                let ang = 2.0 * std::f64::consts::PI * (s as f64) / (segs as f64);
                shaft_obj.push_str(&format!("v {:.6} {:.6} {:.6}\n", r * ang.cos(), r * ang.sin(), z));
            }
        }
        let ring_v = |ri: usize, s: usize| -> usize { 3 + ri * segs + (s % segs) };
        for s in 0..segs {
            shaft_obj.push_str(&format!("f 1 {} {}\n", ring_v(0, s + 1), ring_v(0, s)));
        }
        for ri in 0..(rings.len() - 1) {
            for s in 0..segs {
                let a = ring_v(ri, s);
                let b = ring_v(ri, s + 1);
                let c = ring_v(ri + 1, s + 1);
                let d = ring_v(ri + 1, s);
                shaft_obj.push_str(&format!("f {a} {b} {c}\nf {a} {c} {d}\n"));
            }
        }
        let last_r = rings.len() - 1;
        for s in 0..segs {
            shaft_obj.push_str(&format!("f 2 {} {}\n", ring_v(last_r, s), ring_v(last_r, s + 1)));
        }
        let shaft_geom = import_geometry_bytes_with_explicit_unit(
            &format!("stepped_shaft_neck_{neck_len_mm}mm.obj"),
            Path::new("stepped_shaft.obj"),
            shaft_obj.as_bytes(),
            Some(LengthUnit::Mm),
        )
        .expect("import stepped shaft");
        assert!(shaft_geom.triangles_m.len() > MAX_SHARE_TRIS);
        let shaft_html =
            build_single_share_html(&shaft_geom, &OrbitCamera::from_geometry(&shaft_geom, ViewPreset::Iso), None)
                .expect("stepped shaft with Ø1 mm neck MUST simplify to single connected manifold solid!");
        assert!(
            shaft_html.exported_tris > 15_000 && shaft_html.exported_tris <= MAX_SHARE_TRIS,
            "stepped shaft neck={neck_len_mm}mm exported {} tris",
            shaft_html.exported_tris
        );
    }

    // 7b4. Open-mesh boundary & area preservation regression gates (Codex & Claude Round 5/6):
    //      Decode the actual exported HTML `"tris"` JSON payload and verify that every disconnected
    //      open strip and subdivided flat tab keeps >= 99% of its surface area (never collapsed to slivers!).
    fn parse_html_tris_mm(html: &str) -> Vec<[[f64; 3]; 3]> {
        let marker = "\"tris\":[";
        let start = html.find(marker).expect("exported HTML must contain tris payload") + marker.len();
        let bytes = html.as_bytes();
        let mut tris = Vec::new();
        let mut i = start;
        while i < bytes.len() {
            match bytes[i] {
                b']' => break,
                b'[' => {
                    let row_start = i + 1;
                    let row_end = html[row_start..].find(']').expect("closing triangle bracket") + row_start;
                    let nums: Vec<f64> = html[row_start..row_end]
                        .split(',')
                        .take(9)
                        .map(|s| s.trim().parse::<f64>().expect("finite triangle coord"))
                        .collect();
                    assert_eq!(nums.len(), 9);
                    tris.push([[nums[0], nums[1], nums[2]], [nums[3], nums[4], nums[5]], [nums[6], nums[7], nums[8]]]);
                    i = row_end + 1;
                }
                _ => i += 1,
            }
        }
        tris
    }
    fn tri_area_mm2(t: &[[f64; 3]; 3]) -> f64 {
        let e1 = [t[1][0] - t[0][0], t[1][1] - t[0][1], t[1][2] - t[0][2]];
        let e2 = [t[2][0] - t[0][0], t[2][1] - t[0][1], t[2][2] - t[0][2]];
        let cx = e1[1] * e2[2] - e1[2] * e2[1];
        let cy = e1[2] * e2[0] - e1[0] * e2[2];
        let cz = e1[0] * e2[1] - e1[1] * e2[0];
        0.5 * (cx * cx + cy * cy + cz * cz).sqrt()
    }

    // Fixture A (Codex Round 5/6): 120x100 planar grid (24,000 tris) + 100 separate 100x0.5 mm
    // open strips (200 tris, 50.0 mm² each, 5,000.0 mm² combined).
    let mut open_obj = String::with_capacity(1_200_000);
    let (gx, gy) = (120usize, 100usize);
    for iy in 0..=gy {
        for ix in 0..=gx {
            open_obj.push_str(&format!("v {:.3} {:.3} 0.000\n", ix as f64, iy as f64));
        }
    }
    let grid_v = |ix: usize, iy: usize| -> usize { 1 + iy * (gx + 1) + ix };
    for iy in 0..gy {
        for ix in 0..gx {
            let a = grid_v(ix, iy);
            let b = grid_v(ix + 1, iy);
            let c = grid_v(ix + 1, iy + 1);
            let d = grid_v(ix, iy + 1);
            open_obj.push_str(&format!("f {a} {b} {c}\nf {a} {c} {d}\n"));
        }
    }
    let mut next_v = (gx + 1) * (gy + 1) + 1;
    for s in 0..100usize {
        let z = 10.0 + (s as f64) * 1.0;
        open_obj.push_str(&format!(
            "v 0.000 0.000 {z:.3}\nv 100.000 0.000 {z:.3}\nv 100.000 0.500 {z:.3}\nv 0.000 0.500 {z:.3}\n"
        ));
        let (a, b, c, d) = (next_v, next_v + 1, next_v + 2, next_v + 3);
        open_obj.push_str(&format!("f {a} {b} {c}\nf {a} {c} {d}\n"));
        next_v += 4;
    }
    let open_geom = import_geometry_bytes_with_explicit_unit(
        "open_grid_plus_100_strips.obj",
        Path::new("open_grid_plus_100_strips.obj"),
        open_obj.as_bytes(),
        Some(LengthUnit::Mm),
    )
    .expect("import 101-component open mesh");
    assert_eq!(open_geom.triangles_m.len(), 24_200);
    let open_html = build_single_share_html(&open_geom, &OrbitCamera::from_geometry(&open_geom, ViewPreset::Iso), None)
        .expect("101-component open mesh MUST simplify while preserving all 101 surfaces!");
    assert!(
        open_html.exported_tris <= MAX_SHARE_TRIS && open_html.exported_tris >= MAX_SHARE_TRIS - 2,
        "expected ~{MAX_SHARE_TRIS} exported tris, got {}",
        open_html.exported_tris
    );
    let decoded_open_tris = parse_html_tris_mm(&open_html.html);
    assert_eq!(decoded_open_tris.len(), open_html.exported_tris);
    let mut strip_tri_counts = [0usize; 100];
    let mut strip_areas_mm2 = [0.0f64; 100];
    for t in &decoded_open_tris {
        let z_avg = (t[0][2] + t[1][2] + t[2][2]) / 3.0;
        if z_avg >= 9.5 {
            let idx = (z_avg - 10.0).round() as usize;
            assert!(idx < 100, "unexpected strip z={z_avg}");
            strip_tri_counts[idx] += 1;
            strip_areas_mm2[idx] += tri_area_mm2(t);
        }
    }
    let total_strip_area: f64 = strip_areas_mm2.iter().sum();
    for s in 0..100usize {
        assert!(
            strip_tri_counts[s] >= 2 && strip_areas_mm2[s] >= 49.5,
            "strip #{s} (z={}) collapsed! tris={}, area={:.3} mm² (expected >= 49.5 mm²)",
            10 + s,
            strip_tri_counts[s],
            strip_areas_mm2[s]
        );
    }
    assert!(
        total_strip_area >= 4995.0,
        "combined strip area {total_strip_area:.3} mm² must retain >= 99.9% of 5,000 mm²!"
    );

    // Fixture B (Claude Round 6): Curved sinusoidal skin (120x100 = 24,000 tris) + 12 subdivided
    // flat 10x5 mm tabs (10x10 quads = 200 tris each, 50.0 mm² each; total 26,400 tris).
    // Garland-Heckbert boundary planes must keep >= 99% area on EVERY SINGLE flat tab!
    let mut tabs_obj = String::with_capacity(1_500_000);
    for iy in 0..=gy {
        for ix in 0..=gx {
            let x = ix as f64;
            let y = iy as f64;
            let z = 3.0 * (x / 15.0).sin() * (y / 15.0).cos();
            tabs_obj.push_str(&format!("v {x:.4} {y:.4} {z:.4}\n"));
        }
    }
    for iy in 0..gy {
        for ix in 0..gx {
            let a = grid_v(ix, iy);
            let b = grid_v(ix + 1, iy);
            let c = grid_v(ix + 1, iy + 1);
            let d = grid_v(ix, iy + 1);
            tabs_obj.push_str(&format!("f {a} {b} {c}\nf {a} {c} {d}\n"));
        }
    }
    let mut tab_next_v = (gx + 1) * (gy + 1) + 1;
    for t_idx in 0..12usize {
        let z = 20.0 + (t_idx as f64) * 2.0;
        let base_v = tab_next_v;
        for ty in 0..=10usize {
            for tx in 0..=10usize {
                let x = tx as f64;
                let y = 0.5 * (ty as f64);
                tabs_obj.push_str(&format!("v {x:.4} {y:.4} {z:.4}\n"));
            }
        }
        for ty in 0..10usize {
            for tx in 0..10usize {
                let a = base_v + ty * 11 + tx;
                let b = a + 1;
                let c = a + 12;
                let d = a + 11;
                tabs_obj.push_str(&format!("f {a} {b} {c}\nf {a} {c} {d}\n"));
            }
        }
        tab_next_v += 121;
    }
    let tabs_geom = import_geometry_bytes_with_explicit_unit(
        "curved_skin_plus_12_tabs.obj",
        Path::new("curved_skin_plus_12_tabs.obj"),
        tabs_obj.as_bytes(),
        Some(LengthUnit::Mm),
    )
    .expect("import curved skin + 12 flat tabs");
    assert_eq!(tabs_geom.triangles_m.len(), 26_400);
    let tabs_html = build_single_share_html(&tabs_geom, &OrbitCamera::from_geometry(&tabs_geom, ViewPreset::Iso), None)
        .expect("curved skin + 12 flat tabs MUST simplify cleanly!");
    assert!(tabs_html.exported_tris <= MAX_SHARE_TRIS);
    let decoded_tab_tris = parse_html_tris_mm(&tabs_html.html);
    let mut tab_areas_mm2 = [0.0f64; 12];
    for t in &decoded_tab_tris {
        let z_avg = (t[0][2] + t[1][2] + t[2][2]) / 3.0;
        if z_avg >= 19.0 {
            let idx = ((z_avg - 20.0) / 2.0).round() as usize;
            assert!(idx < 12, "unexpected tab z={z_avg}");
            tab_areas_mm2[idx] += tri_area_mm2(t);
        }
    }
    for (idx, &area) in tab_areas_mm2.iter().enumerate() {
        assert!(area >= 49.5, "flat tab #{idx} shrank to {area:.3} mm² (expected >= 49.5 mm² = 99% of 50 mm²!)");
    }

    // 7c. 9,999-point view-only cloud MUST stride evenly across the full file (div_ceil), NOT truncate at 5,000!
    let mut cloud9999 = String::from("X(mm),Y(mm),Z(mm)\n");
    for idx in 0..9_999usize {
        cloud9999.push_str(&format!("{:.3},0.000,0.000\n", idx as f64 * 0.01));
    }
    let cloud9999_geom = import_geometry_bytes_with_explicit_unit(
        "cloud_9999.csv",
        Path::new("cloud_9999.csv"),
        cloud9999.as_bytes(),
        None,
    )
    .expect("import 9999 cloud");
    let cloud_html =
        build_single_share_html(&cloud9999_geom, &OrbitCamera::from_geometry(&cloud9999_geom, ViewPreset::Iso), None)
            .expect("9999 cloud html");
    assert_eq!(cloud_html.exported_pts, 5_000);
    assert!(
        cloud_html.html.contains(",9999,\"view\""),
        "9,999-pt cloud MUST stride evenly across full file (including Pt #9999), not truncate at #5000!"
    );

    // 7d. Dropped replacement scan path MUST stay protected against explicit HTML/PNG overwrite!
    let scan_drop_path = dir.path().join("dropped_scan.csv");
    fs::write(&scan_drop_path, fs::read(&patch_path).expect("read patch")).expect("write dropped scan");
    let mut st_drop_prot = WindowSessionState::new(WindowConfig {
        input_path: Some(cad_600_path),
        force_software: true,
        ..WindowConfig::default()
    })
    .expect("single cad session");
    st_drop_prot.apply_action(WindowAction::DropFiles { paths: vec![scan_drop_path.clone()] }).expect("drop scan");
    st_drop_prot.apply_action(WindowAction::ConfirmPartialScan).expect("confirm partial scan");
    assert!(st_drop_prot.active_comparison().is_some());
    assert!(
        st_drop_prot.apply_action(WindowAction::ExportShareHtml { out_path: Some(scan_drop_path.clone()) }).is_err(),
        "ExportShareHtml MUST refuse to overwrite an active dropped scan file!"
    );
    assert!(
        st_drop_prot.apply_action(WindowAction::CaptureScreenshot { out_path: Some(scan_drop_path) }).is_err(),
        "CaptureScreenshot MUST refuse to overwrite an active dropped scan file!"
    );

    // 7e. Exact Math.floor Z-buffer + 16x16 tiled floating-point ray occlusion, hole-wall worstIdx
    //     exemption, near-plane clipping & probe clear!
    assert!(before_html.html.contains("var ix=Math.floor(pp[0]),iy=Math.floor(pp[1]);"));
    assert!(before_html.html.contains("if(!isWorst&&D.tris.length){"));
    assert!(before_html.html.contains("if(pp[2]>zbuf[iy*rw+ix]+zBias)continue;"));
    assert!(before_html.html.contains("if(tdep+zBias<pp[2]){occ=true;break;}"));
    assert!(before_html.html.contains("function clipTriNear("));
    assert!(before_html.html.contains("probeL.textContent=activeHint()"));
    assert!(partial_sum.sub_text.starts_with("Partial scan · "), "sub_text: {}", partial_sum.sub_text);
}

#[test]
fn wave3_slice2_interactive_gpu_frame_timing_probe() {
    let _gpu = lock_gpu_test();
    let bench = std::env::var_os("FID_WAVE3_BENCH").is_some();
    let iters = if bench { 24usize } else { 2usize };

    for &(w, h, scale, interacting, tag) in &[
        (1280u32, 800u32, 1.0f64, false, "1280x800_settled"),
        (2560u32, 1600u32, 2.0f64, false, "2560x1600_settled"),
        (2560u32, 1600u32, 2.0f64, true, "2560x1600_drag_fast"),
    ] {
        let mut st = WindowSessionState::new(WindowConfig {
            width: w,
            height: h,
            scale_factor: scale,
            theme: ThemeId::Dark,
            force_software: !bench,
            ..WindowConfig::default()
        })
        .expect("timing studio");
        // Interactive live mode (skips per-frame 16MB SHA-256!)
        st.set_compute_frame_metrics(false);
        if interacting {
            st.apply_action(WindowAction::SetInteracting(true)).expect("set interacting");
        }
        // Warmup frame (builds pipelines & allocates reusable staging buffer)
        st.render_composited_frame().expect("warmup");
        let mut times_ms = Vec::with_capacity(iters);
        for i in 0..iters {
            st.apply_action(WindowAction::OrbitDrag { dx: 3.5, dy: if i % 2 == 0 { 1.0 } else { -1.0 } })
                .expect("orbit");
            let t0 = std::time::Instant::now();
            let frame = st.render_composited_frame().expect("frame");
            assert_eq!(frame.len(), (w as usize) * (h as usize));
            times_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        times_ms.sort_by(|a, b| a.total_cmp(b));
        let med = times_ms[times_ms.len() / 2];
        let min = times_ms[0];
        let max = times_ms[times_ms.len() - 1];
        if bench {
            eprintln!(
                "[WAVE3_BENCH] {tag} backend={} raw={:?} median={med:.2}ms min={min:.2}ms max={max:.2}ms ({:.1} FPS)",
                st.summary().final_backend,
                st.last_raw_dims(),
                1000.0 / med.max(0.01)
            );
        }
    }
}
