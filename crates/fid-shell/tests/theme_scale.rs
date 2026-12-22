//! Acceptance and contract tests for `VIZ.SHELL.THEME.SCALE` (`REQ-001`..`REQ-004`, `AC-1`..`AC-4`)
//! inside `fid-shell`, including full 24-frame (`4 themes × 6 scales`) byte-exact determinism and
//! out-of-process `fid-northstar audit-ui --require-matrix --json` verification.

#![cfg(not(target_family = "wasm"))]
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus_api::{ApiError, ApiReply, BusCall, BusPort, ChannelInfo, PortKind, PrincipalKind};
use fid_canon::{parse, CValue};
use fid_shell::export::export_audit_matrix_for_scales;
use fid_shell::theme::scale::{
    theme_min_target_logical_px, CameraFitTransition, EffectiveScale, FixedDisplayProbe, HeadlessDisplayProbe,
    LogicalSize, MotionPolicy, OsScaleFactor, PanelScaleContext, PanelTransition, ReducedMotionSetting, UiScale,
    MOTION_FEEDBACK_PRESS, MOTION_FEEDBACK_TOAST, MOTION_PANEL_CLOSE, MOTION_PANEL_OPEN,
};
use fid_shell::theme::{DensityMode, MotionToken, ThemeId, ThemeRuntime, ThemeSetting, TokenPackage};
use fid_shell::{
    collect_interactive_nodes, verify_interactive_targets, CameraState, DockArea, DockHost, LogicalViewportSize,
    MessageId, PanelDecl, PanelHost as _, PanelId, PanelUi, ShellBus, UiNode, UiRole, UiStyleToken, DEMO_PANEL_RESULTS,
    DEMO_PANEL_TREE, DEMO_PANEL_VIEWPORT,
};
use fid_surface::Outcome;
use fid_types::{CommandId, Digest};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("workspace root").to_path_buf()
}

fn theme_fixtures_dir() -> PathBuf {
    repo_root().join("fixtures/viz/theme")
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("fid-shell-scale-{name}-{}-{n}", std::process::id()));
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

// ------------------------------------------------------------------ AC-1: Reference button physical size

#[test]
fn ac1_reference_button_physical_size_matches_os_times_user_within_1px() {
    let os_factors = [OsScaleFactor::ONE, OsScaleFactor::ONE_POINT_FIVE, OsScaleFactor::TWO];
    let pkg = TokenPackage::bundled();

    // Test both desktop comfortable (target_min = 32) and shop-floor comfortable (target_min = 48),
    // including an odd non-divisible reference button (97 x 49) to exercise rounding error <= 0.5 px.
    let cases = [
        (ThemeId::Light, LogicalSize::new(120.0, 48.0)),
        (ThemeId::Light, LogicalSize::new(97.0, 49.0)),
        (ThemeId::Floor, LogicalSize::new(160.0, 64.0)),
    ];

    let mut checked = 0usize;
    for (theme_id, ref_logical) in cases {
        let mut rt = ThemeRuntime::from_package(
            pkg.clone(),
            match theme_id {
                ThemeId::Light => ThemeSetting::Light,
                ThemeId::Dark => ThemeSetting::Dark,
                ThemeId::Hc => ThemeSetting::HighContrast,
                ThemeId::Floor => ThemeSetting::ShopFloor,
            },
            ThemeId::Light,
        );
        for &os in &os_factors {
            let probe = FixedDisplayProbe::with_scale_and_motion(os, false);
            let _ = rt.refresh_display_prefs_from_probe(&probe);
            assert_eq!(rt.os_scale_factor(), os);

            for &scale in &UiScale::ALL {
                let _ = rt.apply_committed_setting(UiScale::KEY, &scale.to_cvalue()).expect("apply valid scale");
                assert_eq!(rt.ui_scale(), scale);

                let ctx = rt.panel_scale_context().expect("scale context");
                assert_eq!(ctx.effective_scale, EffectiveScale::new(os, scale));

                let mut ui = PanelUi::with_scale_context(PanelId::parse("viz.ref_panel").unwrap(), ctx);
                ui.button_sized(
                    "ref_btn",
                    fid_shell::UntrustedText::from_content("Reference Action"),
                    CommandId::parse("view.fit@1").ok(),
                    "enabled",
                    ref_logical,
                );
                let nodes = ui.finish();
                assert_eq!(nodes.len(), 1);
                let btn = &nodes[0];

                let expected_w = ref_logical.width() * os.factor() * scale.factor();
                let expected_h = ref_logical.height() * os.factor() * scale.factor();
                let err_w = (f64::from(btn.physical_size.width) - expected_w).abs();
                let err_h = (f64::from(btn.physical_size.height) - expected_h).abs();

                assert!(
                    err_w <= 0.5,
                    "theme={theme_id:?} os={os} user={scale}: phys_w={} expected={expected_w} err={err_w}",
                    btn.physical_size.width
                );
                assert!(
                    err_h <= 0.5,
                    "theme={theme_id:?} os={os} user={scale}: phys_h={} expected={expected_h} err={err_h}",
                    btn.physical_size.height
                );

                // Verify LogicalViewportSize::physical_size_for_scale agrees across all 18 (os, user) combos.
                let (vp_w, vp_h) = LogicalViewportSize::physical_size_for_scale(640, 480, ctx.effective_scale)
                    .expect("scaled viewport size");
                assert!((f64::from(vp_w) - 640.0 * os.factor() * scale.factor()).abs() <= 0.5);
                assert!((f64::from(vp_h) - 480.0 * os.factor() * scale.factor()).abs() <= 0.5);

                checked += 1;
            }
        }
    }
    assert_eq!(checked, 3 * 3 * 6);

    // Zero or overflow viewport dimensions fail closed.
    assert!(LogicalViewportSize::physical_size_for_scale(0, 480, EffectiveScale::IDENTITY).is_err());
    assert!(LogicalViewportSize::physical_size_for_scale(
        10_000,
        10_000,
        EffectiveScale::new(OsScaleFactor::TWO, UiScale::PCT_200),
    )
    .is_err());
}

// ------------------------------------------------------------------ REQ-002 & AC-4: Interactive target floors

#[test]
fn req002_and_ac4_interactive_target_floors_across_all_themes_densities_and_scales() {
    let pkg = TokenPackage::bundled();
    let mut host = DockHost::new(1);
    host.register_demo_panels().expect("register demo panels");

    // Register a hostile panel requesting tiny/zero/NaN interactive targets alongside non-interactive text.
    let hostile_id = PanelId::parse("viz.hostile_targets").unwrap();
    host.register(PanelDecl {
        id: hostile_id.clone(),
        owning_crate: "fid-shell".to_string(),
        title: MessageId::parse("panel.viz.hostile.title").unwrap(),
        default_area: DockArea::Right,
        is_viewport: false,
        redact_in_capture: false,
        render: Box::new(|ui| {
            use fid_shell::UntrustedText;
            ui.heading("hdr", UntrustedText::from_content("Tiny Widgets"), None);
            ui.text(
                "caption",
                UntrustedText::from_content("Non-interactive note"),
                UiStyleToken::TextSecondary,
                UiStyleToken::SurfaceBase,
            );
            ui.status_chip(
                "chip",
                "[OK]",
                UntrustedText::from_content("CONFORMS"),
                UiStyleToken::StatusConforms,
                UiStyleToken::SurfaceRaised,
            );
            ui.button_sized(
                "tiny_btn",
                UntrustedText::from_content("Tiny"),
                None,
                "enabled",
                LogicalSize::new(8.0, 8.0),
            );
            ui.button_sized(
                "zero_btn",
                UntrustedText::from_content("Zero"),
                None,
                "enabled",
                LogicalSize::new(0.0, 0.0),
            );
            ui.button_sized(
                "nan_btn",
                UntrustedText::from_content("NaN"),
                None,
                "enabled",
                LogicalSize::new(f64::NAN, -5.0),
            );
            ui.tree("tree", UntrustedText::from_content("Hostile Tree"), "2 items", |t| {
                t.tree_item_sized(
                    "tiny_item",
                    UntrustedText::from_content("Item A"),
                    "selected",
                    true,
                    LogicalSize::new(10.0, 12.0),
                );
                t.tree_item_sized(
                    "neg_item",
                    UntrustedText::from_content("Item B"),
                    "unselected",
                    false,
                    LogicalSize::new(-20.0, 4.0),
                );
            });
            ui.viewport_slot_sized(
                "tiny_vp",
                UntrustedText::from_content("Mini Canvas"),
                "ready",
                LogicalSize::new(6.0, 6.0),
            );
        }),
    })
    .expect("register hostile panel");

    let panel_ids = [
        PanelId::parse(DEMO_PANEL_VIEWPORT).unwrap(),
        PanelId::parse(DEMO_PANEL_TREE).unwrap(),
        PanelId::parse(DEMO_PANEL_RESULTS).unwrap(),
        hostile_id.clone(),
    ];

    let mut combos = 0usize;
    for theme_id in ThemeId::ALL {
        for density in DensityMode::ALL {
            let tokens = pkg.resolve_theme(theme_id, density).expect("resolve theme");
            let expected_min = match (theme_id, density) {
                (ThemeId::Floor, DensityMode::Comfortable) => 48.0,
                (ThemeId::Floor, DensityMode::Compact) => 44.0,
                (_, DensityMode::Comfortable) => 32.0,
                (_, DensityMode::Compact) => 24.0,
            };
            assert_eq!(theme_min_target_logical_px(tokens), expected_min);

            for &scale in &UiScale::ALL {
                assert!(
                    f64::from(tokens.effective_target_min_px(scale.percent_u16())) >= expected_min,
                    "effective_target_min_px dropped below {expected_min} for {theme_id:?}/{density:?} @ {scale}"
                );
                let ctx = PanelScaleContext::from_tokens(
                    tokens,
                    EffectiveScale::new(OsScaleFactor::ONE, scale),
                    MotionPolicy::STANDARD,
                );
                let mut total_interactive = 0usize;
                for pid in &panel_ids {
                    let nodes = host.render_panel_with_scale(pid, ctx).expect("render panel with scale");
                    let interactive = collect_interactive_nodes(&nodes);
                    total_interactive += interactive.len();
                    let violations = verify_interactive_targets(&nodes, expected_min);
                    assert!(
                        violations.is_empty(),
                        "target-size violations in {pid} for {theme_id:?}/{density:?} @ {scale}: {violations:?}"
                    );
                    for node in interactive {
                        assert!(
                            node.logical_size.width() >= expected_min && node.logical_size.height() >= expected_min,
                            "widget {} logical {:?} < {expected_min}",
                            node.widget_id,
                            node.logical_size
                        );
                    }

                    // Verify non-interactive caption text on Floor is NOT inflated to 48 px at 75%/100%.
                    if pid == &hostile_id && theme_id == ThemeId::Floor && scale.percent() <= 100 {
                        let caption =
                            nodes.iter().find(|n| n.widget_id.ends_with("/caption")).expect("caption node present");
                        assert!(!caption.interactive);
                        assert!(
                            caption.logical_size.height() < expected_min,
                            "non-interactive caption should not be inflated to {expected_min}, got {:?}",
                            caption.logical_size
                        );
                    }
                }
                assert_eq!(
                    total_interactive, 11,
                    "expected 11 interactive nodes across demo + hostile panels (2 vp + 3 tree + 0 results + 6 hostile)"
                );
                combos += 1;
            }
        }
    }
    assert_eq!(combos, 4 * 2 * 6);

    // Also verify external pkg-ok fixture custom floors (Floor = 52 px, Light = 36 px) at 75% scale.
    let (pkg_ok, diags) = TokenPackage::load_from_dir(&theme_fixtures_dir().join("pkg-ok")).expect("load pkg-ok");
    assert!(diags.is_empty());
    for (theme_id, expected_min) in [(ThemeId::Floor, 52.0), (ThemeId::Light, 36.0)] {
        let tokens = pkg_ok.resolve_theme(theme_id, DensityMode::Comfortable).expect("resolve pkg-ok");
        assert_eq!(theme_min_target_logical_px(tokens), expected_min);
        let ctx = PanelScaleContext::from_tokens(
            tokens,
            EffectiveScale::new(OsScaleFactor::ONE, UiScale::PCT_75),
            MotionPolicy::STANDARD,
        );
        let nodes = host.render_panel_with_scale(&hostile_id, ctx).expect("render hostile under pkg-ok");
        assert!(verify_interactive_targets(&nodes, expected_min).is_empty());
    }

    // Falsifiability negative check: artificially shrinking an interactive node is caught by verify_interactive_targets.
    let floor_tokens = pkg.resolve_theme(ThemeId::Floor, DensityMode::Comfortable).unwrap();
    let ctx = PanelScaleContext::from_tokens(floor_tokens, EffectiveScale::IDENTITY, MotionPolicy::STANDARD);
    let mut nodes = host.render_panel_with_scale(&PanelId::parse(DEMO_PANEL_TREE).unwrap(), ctx).unwrap();
    let expected_widget_id = {
        let tree = nodes.iter_mut().find(|n| n.role == UiRole::Tree).unwrap();
        let first_item: &mut UiNode = tree.children.first_mut().unwrap();
        first_item.logical_size = LogicalSize::new(30.0, 30.0);
        first_item.widget_id.clone()
    };
    let violations = verify_interactive_targets(&nodes, 48.0);
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].widget_id, expected_widget_id);
}

// ------------------------------------------------------------------ REQ-003 & AC-3: Reduced motion & transitions

#[test]
fn req003_and_ac3_reduced_motion_truth_table_and_next_frame_completion() {
    let pkg = TokenPackage::bundled();
    let (pkg_ok, _) = TokenPackage::load_from_dir(&theme_fixtures_dir().join("pkg-ok")).expect("load pkg-ok");

    // 1. Full 3 x 2 truth table via ThemeRuntime.
    let truth = [
        (ReducedMotionSetting::On, false, true),
        (ReducedMotionSetting::On, true, true),
        (ReducedMotionSetting::Off, false, false),
        (ReducedMotionSetting::Off, true, false),
        (ReducedMotionSetting::System, false, false),
        (ReducedMotionSetting::System, true, true),
    ];
    for (setting, os_rm, expected_reduced) in truth {
        let mut rt = ThemeRuntime::from_package(pkg.clone(), ThemeSetting::Light, ThemeId::Light);
        let _ = rt.apply_committed_setting(ReducedMotionSetting::KEY, &setting.to_cvalue()).unwrap();
        let _ = rt.set_os_reduced_motion(os_rm);
        assert_eq!(rt.motion_policy(), MotionPolicy::new(expected_reduced), "setting={setting:?} os={os_rm}");

        let tokens = rt.active_tokens().unwrap();
        let all = rt.motion_policy().resolve_all_durations_ms(tokens);
        assert_eq!(all.len(), 4);
        for name in [MOTION_FEEDBACK_PRESS, MOTION_FEEDBACK_TOAST, MOTION_PANEL_CLOSE, MOTION_PANEL_OPEN] {
            let ms = rt.motion_duration_ms(name).expect("known motion token");
            assert_eq!(all.get(name), Some(&ms));
            if expected_reduced {
                assert_eq!(ms, 0, "expected 0 ms for {name} under reduced motion");
            } else {
                assert!(ms > 0 && ms <= 250, "expected 1..=250 ms for {name}, got {ms}");
            }
        }
    }

    // 2. Verify all 4 pkg-ok tokens AND a malformed token with non-zero reduced_duration_ms become 0 under REDUCED.
    let pkg_ok_light = pkg_ok.resolve_theme(ThemeId::Light, DensityMode::Comfortable).unwrap();
    for (ms_val, name) in [
        (&pkg_ok_light.motion[MOTION_FEEDBACK_PRESS], MOTION_FEEDBACK_PRESS),
        (&pkg_ok_light.motion[MOTION_FEEDBACK_TOAST], MOTION_FEEDBACK_TOAST),
        (&pkg_ok_light.motion[MOTION_PANEL_CLOSE], MOTION_PANEL_CLOSE),
        (&pkg_ok_light.motion[MOTION_PANEL_OPEN], MOTION_PANEL_OPEN),
    ] {
        assert_eq!(MotionPolicy::REDUCED.duration_ms(ms_val), 0, "pkg-ok {name}");
        assert_eq!(MotionPolicy::REDUCED.duration(ms_val), Duration::ZERO);
        assert!(MotionPolicy::STANDARD.duration_ms(ms_val) > 0);
        assert_eq!(
            MotionPolicy::STANDARD.duration(ms_val).as_millis(),
            u128::from(MotionPolicy::STANDARD.duration_ms(ms_val))
        );
    }
    let malformed = MotionToken { duration_ms: 180, reduced_duration_ms: 75, easing: [0.2, 0.0, 0.0, 1.0] };
    assert_eq!(MotionPolicy::REDUCED.duration_ms(&malformed), 0);
    assert_eq!(MotionPolicy::REDUCED.duration(&malformed), Duration::ZERO);
    assert_eq!(malformed.effective_duration_ms(true), 0);
    assert_eq!(malformed.effective_duration(true), Duration::ZERO);

    // 3. AC-3: DockHost::show_with_motion (panel open) + CameraFitTransition (fit-to-view) complete on NEXT frame
    //    under MotionPolicy::REDUCED, vs multi-frame under MotionPolicy::STANDARD.
    let mut host = DockHost::new(42);
    host.register_demo_panels().unwrap();
    let tree_id = PanelId::parse(DEMO_PANEL_TREE).unwrap();
    host.close(&tree_id).unwrap();
    assert!(host.hidden_panels().contains(&tree_id));

    let light = pkg.resolve_theme(ThemeId::Light, DensityMode::Comfortable).unwrap();
    let start_cam = CameraState::default();
    let fit_cam =
        CameraState { eye: [25.0, 40.0, 60.0], target: [2.0, -1.0, 0.5], up: [0.0, 1.0, 0.0], fov_y_rad: 0.55 };

    // Reduced motion ON -> both complete on the very first 16 ms frame.
    let mut panel_open_red = host.show_with_motion(&tree_id, light, MotionPolicy::REDUCED).unwrap();
    assert!(!host.hidden_panels().contains(&tree_id));
    assert_eq!(host.focused(), Some(&tree_id));
    let mut cam_fit_red = CameraFitTransition::from_tokens(start_cam, fit_cam, light, MotionPolicy::REDUCED);
    assert_eq!(panel_open_red.duration_ms(), 0);
    assert_eq!(cam_fit_red.duration_ms(), 0);

    // Hostile dt_ms values are safely ignored without completing or producing NaN.
    assert!(!panel_open_red.step(-16.0));
    assert!(!panel_open_red.step(f64::NAN));
    assert!(!panel_open_red.step(f64::INFINITY));
    assert!(!cam_fit_red.step(-16.0));
    assert!(!cam_fit_red.step(f64::NAN));
    assert!(!cam_fit_red.step(f64::INFINITY));
    assert!(!panel_open_red.is_complete());
    assert!(!cam_fit_red.is_complete());

    // Single next frame (16.0 ms) completes BOTH panel open AND camera fit-to-view.
    assert!(panel_open_red.step(16.0));
    assert!(cam_fit_red.step(16.0));
    assert!(panel_open_red.is_complete());
    assert_eq!(panel_open_red.progress(), 1.0);
    assert!(cam_fit_red.is_complete());
    assert_eq!(cam_fit_red.progress(), 1.0);
    assert_eq!(cam_fit_red.current(), fit_cam);

    // Contrast: Reduced motion OFF -> both animate across multiple 16 ms frames (200 ms total).
    host.close(&tree_id).unwrap();
    let mut panel_open_std = host.show_with_motion(&tree_id, light, MotionPolicy::STANDARD).unwrap();
    let mut cam_fit_std = CameraFitTransition::from_tokens(start_cam, fit_cam, light, MotionPolicy::STANDARD);
    assert_eq!(panel_open_std.duration_ms(), 200);
    assert_eq!(cam_fit_std.duration_ms(), 200);
    assert!(!panel_open_std.step(16.0));
    assert!(!cam_fit_std.step(16.0));
    assert!(!panel_open_std.is_complete());
    assert!(!cam_fit_std.is_complete());
    assert_ne!(cam_fit_std.current(), start_cam);
    assert_ne!(cam_fit_std.current(), fit_cam);
    for _ in 0..12 {
        let _ = panel_open_std.step(16.0);
        let _ = cam_fit_std.step(16.0);
    }
    assert!(panel_open_std.is_complete());
    assert!(cam_fit_std.is_complete());
    assert_eq!(cam_fit_std.current(), fit_cam);

    // Close transition matches motion.panel.close (150 ms standard, 0 ms reduced).
    let mut p_close = PanelTransition::panel_close(light, MotionPolicy::REDUCED).unwrap();
    assert_eq!(p_close.duration_ms(), 0);
    assert!(p_close.step(16.0));
}

// ------------------------------------------------------------------ REQ-004: Mock ShellBus & scope precedence

#[test]
fn req004_mock_bus_enforces_bus_only_mutations_invalid_rejection_and_scope_precedence() {
    #[derive(Default)]
    struct MockShellSettingsPort {
        user: BTreeMap<String, CValue>,
        machine: BTreeMap<String, CValue>,
        inject_corrupt_motion: bool,
    }

    impl MockShellSettingsPort {
        fn effective(&self, key: &str) -> CValue {
            if key == ReducedMotionSetting::KEY && self.inject_corrupt_motion {
                return CValue::Str("bogus_motion".to_string());
            }
            if let Some(v) = self.user.get(key) {
                return v.clone();
            }
            if let Some(v) = self.machine.get(key) {
                return v.clone();
            }
            match key {
                ThemeSetting::KEY => CValue::Str("system".to_string()),
                UiScale::KEY => CValue::Num(100.0),
                ReducedMotionSetting::KEY => CValue::Str("system".to_string()),
                _ => CValue::Null,
            }
        }
    }

    impl BusPort for MockShellSettingsPort {
        fn channel(&self) -> ChannelInfo {
            ChannelInfo { kind: PortKind::Cli, identity: "user:mock".to_string(), session: "mock-scale".to_string() }
        }
        fn principal_kind(&self) -> PrincipalKind {
            PrincipalKind::Human
        }
        fn confirm_human(&mut self) -> Result<(), ApiError> {
            Ok(())
        }
        fn call_cancellable(&mut self, call: &BusCall, _: std::sync::Arc<dyn fid_bus_api::CancelFlag>) -> ApiReply {
            let fail = |reason: &str, detail: &str| {
                ApiReply::Failed(ApiError::new("validation", reason, detail, fid_bus_api::ApiStage::Validate).unwrap())
            };
            match call.command.as_str() {
                "settings.set_value@1" => {
                    let CValue::Obj(obj) = &call.params else {
                        return fail("schema", "params must be object");
                    };
                    let key = match obj.get("key") {
                        Some(CValue::Str(s)) => s.as_str(),
                        _ => "",
                    };
                    let scope = match obj.get("scope") {
                        Some(CValue::Str(s)) => s.as_str(),
                        _ => "",
                    };
                    let Some(val) = obj.get("value") else {
                        return fail("schema", "missing value");
                    };
                    let valid = match key {
                        UiScale::KEY => UiScale::from_cvalue(val).is_ok(),
                        ReducedMotionSetting::KEY => ReducedMotionSetting::from_cvalue(val).is_ok(),
                        ThemeSetting::KEY => matches!(val, CValue::Str(s) if ThemeSetting::parse(s).is_ok()),
                        _ => false,
                    };
                    if !valid {
                        return fail("schema", &format!("validation failed for {key}"));
                    }
                    match scope {
                        "user" => {
                            self.user.insert(key.to_string(), val.clone());
                        }
                        "machine" => {
                            self.machine.insert(key.to_string(), val.clone());
                        }
                        _ => {
                            return fail("scope_not_allowed", &format!("scope_not_allowed: {scope}"));
                        }
                    }
                    ApiReply::Committed { entry: Digest::from_bytes([0x66; 32]), result: Some(CValue::Null) }
                }
                "settings.list_values@1" => {
                    let prefix = match &call.params {
                        CValue::Obj(m) => match m.get("prefix") {
                            Some(CValue::Str(s)) => s.as_str(),
                            _ => "",
                        },
                        _ => "",
                    };
                    let mut rows = Vec::new();
                    for key in [ThemeSetting::KEY, UiScale::KEY, ReducedMotionSetting::KEY] {
                        if key.starts_with(prefix) {
                            let mut row = BTreeMap::new();
                            row.insert("key".to_string(), CValue::Str(key.to_string()));
                            row.insert("value".to_string(), self.effective(key));
                            rows.push(CValue::Obj(row));
                        }
                    }
                    ApiReply::Computed { result: Some(CValue::Arr(rows)) }
                }
                _ => ApiReply::Computed { result: Some(CValue::Null) },
            }
        }
    }

    let mut rt = ThemeRuntime::from_package(TokenPackage::bundled(), ThemeSetting::System, ThemeId::Light);
    assert!(!rt.refresh_display_prefs_from_probe(&HeadlessDisplayProbe));
    let mut bus = ShellBus::new(Box::new(MockShellSettingsPort::default()));

    // 1. Machine scale = 125% activates cleanly and bumps scale_epoch + render_epoch (not theme/motion epochs).
    let (te0, se0, me0, re0) = (rt.theme_epoch(), rt.scale_epoch(), rt.motion_epoch(), rt.render_epoch());
    let env = rt.set_ui_scale_via_bus(&mut bus, "machine", UiScale::PCT_125).expect("machine scale");
    assert_eq!(env.outcome, Outcome::Committed);
    assert_eq!(rt.ui_scale(), UiScale::PCT_125);
    assert_eq!(
        (rt.theme_epoch(), rt.scale_epoch(), rt.motion_epoch(), rt.render_epoch()),
        (te0, se0 + 1, me0, re0 + 1)
    );

    // 2. User scale = 175% overrides machine and bumps scale_epoch + render_epoch.
    let env2 = rt.set_ui_scale_via_bus(&mut bus, "user", UiScale::PCT_175).expect("user scale");
    assert_eq!(env2.outcome, Outcome::Committed);
    assert_eq!(rt.ui_scale(), UiScale::PCT_175);
    assert_eq!(rt.scale_epoch(), se0 + 2);

    // 3. Shadowed machine write while user is set commits on bus with ZERO spurious epoch bump!
    let (se_before, re_before) = (rt.scale_epoch(), rt.render_epoch());
    let env3 = rt.set_ui_scale_via_bus(&mut bus, "machine", UiScale::PCT_75).expect("shadowed machine scale");
    assert_eq!(env3.outcome, Outcome::Committed);
    assert_eq!(rt.ui_scale(), UiScale::PCT_175);
    assert_eq!(rt.scale_epoch(), se_before, "shadowed machine write must NOT bump scale_epoch");
    assert_eq!(rt.render_epoch(), re_before, "shadowed machine write must NOT bump render_epoch");

    // 4. Same precedence check for viz.shell.reduced_motion.
    let me_before = rt.motion_epoch();
    assert_eq!(
        rt.set_reduced_motion_via_bus(&mut bus, "user", ReducedMotionSetting::On).unwrap().outcome,
        Outcome::Committed
    );
    assert_eq!(rt.motion_policy(), MotionPolicy::REDUCED);
    assert_eq!(rt.motion_epoch(), me_before + 1);
    let me_user = rt.motion_epoch();
    assert_eq!(
        rt.set_reduced_motion_via_bus(&mut bus, "machine", ReducedMotionSetting::Off).unwrap().outcome,
        Outcome::Committed
    );
    assert_eq!(rt.motion_policy(), MotionPolicy::REDUCED);
    assert_eq!(rt.motion_epoch(), me_user, "shadowed machine motion write must NOT bump motion_epoch");

    // 5. Invalid committed values rejected without changing state or epochs.
    let snap = (rt.ui_scale(), rt.reduced_motion_setting(), rt.scale_epoch(), rt.motion_epoch(), rt.render_epoch());
    for bad in [CValue::Num(110.0), CValue::U64(100), CValue::Str("100".into()), CValue::Num(f64::NAN)] {
        assert!(rt.apply_committed_setting(UiScale::KEY, &bad).is_err());
    }
    assert_eq!(
        (rt.ui_scale(), rt.reduced_motion_setting(), rt.scale_epoch(), rt.motion_epoch(), rt.render_epoch()),
        snap
    );

    // 6. Transactional sync_all_settings_from_bus leaves ALL state unchanged if ANY key fails validation.
    let mut corrupt_port = MockShellSettingsPort { inject_corrupt_motion: true, ..Default::default() };
    corrupt_port.user.insert(UiScale::KEY.to_string(), CValue::Num(200.0));
    corrupt_port.user.insert(ThemeSetting::KEY.to_string(), CValue::Str("dark".to_string()));
    let mut corrupt_bus = ShellBus::new(Box::new(corrupt_port));
    assert!(rt.sync_all_settings_from_bus(&mut corrupt_bus).is_err());
    assert_eq!(rt.setting(), ThemeSetting::System, "theme must NOT partially apply on transactional error");
    assert_eq!(rt.ui_scale(), UiScale::PCT_175, "scale must NOT partially apply on transactional error");
    assert_eq!(rt.scale_epoch(), snap.2);
    assert_eq!(rt.render_epoch(), snap.4);

    // Audit bus commands: strictly 5 W2 `settings.set_value@1` mutations paired with 5 R0 `settings.list_values@1`
    // scope-precedence reconciliations (zero other commands).
    let set_count = bus.submitted_commands().iter().filter(|c| c.as_str() == "settings.set_value@1").count();
    let list_count = bus.submitted_commands().iter().filter(|c| c.as_str() == "settings.list_values@1").count();
    assert_eq!(set_count, 5);
    assert_eq!(list_count, 5);
    assert_eq!(bus.submitted_commands().len(), set_count + list_count);
}

// ------------------------------------------------------------------ 24-frame (4 x 6) audit-ui determinism + CLI check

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

        let isolated_target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("fid-northstar-scale-isolated-build");
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let run_build = |offline: bool| {
            let mut cmd = Command::new(&cargo);
            cmd.arg("build");
            if offline {
                cmd.arg("--offline");
            }
            cmd.args(["--locked", "-q", "--manifest-path"])
                .arg(root.join("Cargo.toml"))
                .args(["-p", "fid-northstar", "--bin", "fid-northstar", "--target-dir"])
                .arg(&isolated_target)
                .env_remove("CARGO_TARGET_DIR")
                .env_remove("RUSTFLAGS")
                .env_remove("CARGO_ENCODED_RUSTFLAGS")
                .env_remove("RUSTC_WRAPPER")
                .env_remove("RUSTC_WORKSPACE_WRAPPER")
                .stdin(Stdio::null());
            cmd.output().expect("spawn isolated cargo build for fid-northstar")
        };
        let offline_out = run_build(true);
        if !offline_out.status.success() {
            let fallback = run_build(false);
            assert!(
                fallback.status.success(),
                "isolated cargo build -p fid-northstar failed:\n{}",
                String::from_utf8_lossy(&fallback.stderr)
            );
        }
        let built = isolated_target.join("debug").join(format!("fid-northstar{exe_suffix}"));
        assert!(built.is_file(), "expected built binary at {}", built.display());
        built
    })
}

fn collect_relative_files(root: &Path, cur: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
    for entry in fs::read_dir(cur).expect("read dir") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if entry.file_type().expect("file type").is_dir() {
            collect_relative_files(root, &path, out);
        } else {
            let rel = path.strip_prefix(root).expect("relative path").to_path_buf();
            out.insert(rel, fs::read(&path).expect("read exported file"));
        }
    }
}

#[test]
fn audit_ui_all_24_frames_6_scales_deterministic_and_passes_out_of_process() {
    let root = repo_root();
    let tmp = TempDirGuard::new("audit-ui-24");
    let a1 = tmp.path().join("a1");
    let a2 = tmp.path().join("a2");

    // Empty and duplicate scale slices must fail closed.
    assert!(export_audit_matrix_for_scales(&root, &tmp.path().join("empty"), &[], OsScaleFactor::ONE).is_err());
    assert!(export_audit_matrix_for_scales(
        &root,
        &tmp.path().join("dup"),
        &[UiScale::PCT_100, UiScale::PCT_100],
        OsScaleFactor::ONE,
    )
    .is_err());

    let s1 = export_audit_matrix_for_scales(&root, &a1, &UiScale::ALL, OsScaleFactor::ONE)
        .expect("export 24-frame matrix a1");
    let s2 = export_audit_matrix_for_scales(&root, &a2, &UiScale::ALL, OsScaleFactor::ONE)
        .expect("export 24-frame matrix a2");
    assert_eq!(s1.frames_exported, 24);
    assert_eq!(s2.frames_exported, 24);
    assert_eq!(s1.status_pairs_exported, 8);
    assert_eq!(s1.manifest_digest, s2.manifest_digest);

    // Byte-for-byte D0 determinism across every exported file in the 24-frame matrix.
    let mut files1 = BTreeMap::new();
    let mut files2 = BTreeMap::new();
    collect_relative_files(&a1, &a1, &mut files1);
    collect_relative_files(&a2, &a2, &mut files2);
    assert_eq!(files1.len(), 24 * 3 + 2);
    assert_eq!(files1, files2, "24-frame export must be 100% byte-identical across runs");

    // Out-of-process fid-northstar audit-ui --require-matrix --json over all 24 frames.
    let northstar = resolve_fid_northstar_bin();
    let output = Command::new(northstar)
        .arg("audit-ui")
        .arg(&a1)
        .args(["--require-matrix", "--json"])
        .stdin(Stdio::null())
        .output()
        .expect("run fid-northstar audit-ui on 24-frame matrix");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "fid-northstar audit-ui 24-frame matrix failed ({:?}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status.code()
    );
    let report = parse(stdout.as_bytes()).expect("parse audit-ui JSON");
    let CValue::Obj(obj) = report else {
        panic!("expected JSON object from audit-ui");
    };
    assert_eq!(obj.get("passed"), Some(&CValue::Bool(true)), "report: {stdout}");
    assert_eq!(obj.get("matrix_complete"), Some(&CValue::Bool(true)), "report: {stdout}");
    assert_eq!(obj.get("frames_audited"), Some(&CValue::Num(24.0)), "report: {stdout}");
    assert_eq!(obj.get("a11y_format"), Some(&CValue::Str("canonical".to_string())), "report: {stdout}");
    assert_eq!(obj.get("a11y_completeness_pct"), Some(&CValue::Num(100.0)), "report: {stdout}");
    assert_eq!(obj.get("cvd_moonshot_35_met"), Some(&CValue::Bool(true)), "report: {stdout}");
    assert_eq!(obj.get("findings"), Some(&CValue::Arr(Vec::new())), "expected 0 findings: {stdout}");
}
