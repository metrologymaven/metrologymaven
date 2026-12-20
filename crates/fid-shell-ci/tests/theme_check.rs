//! Acceptance and boundary verification suite for `VIZ.SHELL.THEME.CHECK` (`AC-1`..`AC-3`,
//! `REQ-001`..`REQ-004`).
//!
//! Cites WCAG 2.2 criteria strictly by criterion number (`1.4.3`, `1.4.6`, `2.4.7`, `1.4.11`,
//! `2.5.8`) without reproducing copyrighted standards prose (`CONSTITUTION §5`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_shell::{
    render_panels_headless, CheckedState, DensityMode, DockArea, DockHost, EffectiveScale, MessageId, MotionPolicy,
    PanelDecl, PanelHost as _, PanelId, PanelRenderOptions, PanelScaleContext, Rgb8, ThemeId, ThemeTokens,
    TokenPackage, UiStyleToken, WidgetRenderState,
};
use fid_shell_ci::theme_check::{
    is_large_text, required_text_contrast, run_theme_check_bundled, run_theme_check_on_dir, run_theme_check_with_host,
    wcag_contrast_ratio, ThemeCheckConfig, CRITERION_FOCUS_VISIBLE, CRITERION_NON_TEXT_CONTRAST, CRITERION_TARGET_SIZE,
    CRITERION_TEXT_CONTRAST_AA, CRITERION_TEXT_CONTRAST_AAA, REPORT_FORMAT,
};
use fid_types::CommandId;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("workspace root").to_path_buf()
}

fn cli_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fid-shell-ci")
}

fn load_pkg_ok_themes(density: DensityMode) -> BTreeMap<ThemeId, ThemeTokens> {
    let dir = repo_root().join("fixtures/viz/theme/pkg-ok");
    let (pkg, diags) = TokenPackage::load_from_dir(&dir).expect("load pkg-ok");
    assert!(diags.is_empty(), "expected zero diagnostics for pkg-ok, got {diags:?}");
    pkg.themes_for_density(density)
}

fn make_single_panel_host(
    panel_id: &str,
    title_msg: &str,
    render: impl FnMut(&mut fid_shell::PanelUi) + 'static,
) -> DockHost {
    let mut host = DockHost::new(1);
    host.register(PanelDecl {
        id: PanelId::parse(panel_id).expect("valid panel id"),
        owning_crate: "fid-shell-ci".to_string(),
        title: MessageId::parse(title_msg).expect("valid msg id"),
        default_area: DockArea::Center,
        is_viewport: false,
        redact_in_capture: false,
        render: Box::new(render),
    })
    .expect("register test panel");
    host
}

// ------------------------------------------------------------------ AC-1 & Bundled Parity

#[test]
fn ac1_demo_panels_pkg_ok_all_themes_and_states_pass() {
    let pkg_dir = repo_root().join("fixtures/viz/theme/pkg-ok");
    let report = run_theme_check_on_dir(&pkg_dir, &ThemeCheckConfig::default()).expect("run on pkg-ok");

    assert_eq!(report.format, REPORT_FORMAT);
    assert!(report.passed, "expected AC-1 pass on pkg-ok, got findings:\n{}", report.format_human());
    assert!(report.findings.is_empty());
    assert_eq!(report.summary.themes_checked, 4);
    assert_eq!(report.summary.states_checked, 4);
    assert_eq!(report.summary.panels_checked, 3);
    assert!(
        report.summary.widgets_checked >= 15,
        "expected >= 15 widgets audited, got {}",
        report.summary.widgets_checked
    );
    assert!(
        report.summary.text_checks >= 4 * 4 * 12,
        "expected 4 themes * 4 states * >=12 text widgets, got {}",
        report.summary.text_checks
    );
    assert!(report.summary.focus_checks >= 4 * 5, "expected >= 20 focus checks, got {}", report.summary.focus_checks);
    assert!(
        report.summary.target_size_checks >= 4 * 5,
        "expected >= 20 target size checks, got {}",
        report.summary.target_size_checks
    );

    // Compact density on pkg-ok also passes across all 4 themes x 4 states.
    let compact_cfg = ThemeCheckConfig { density: DensityMode::Compact, ..ThemeCheckConfig::default() };
    let compact = run_theme_check_on_dir(&pkg_dir, &compact_cfg).expect("run compact on pkg-ok");
    assert!(compact.passed, "expected compact pass, got:\n{}", compact.format_human());

    // CLI subprocess AC-1 verification: exits 0 with canonical theme-check-report@1 JSON.
    let output = Command::new(cli_bin())
        .args(["theme-check", "--package", pkg_dir.to_str().expect("utf8 path"), "--json"])
        .output()
        .expect("run fid-shell-ci CLI");
    assert_eq!(
        output.status.code(),
        Some(0),
        "expected CLI exit 0 on pkg-ok, stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed = fid_canon::parse_with_limits(output.stdout.trim_ascii_end(), 1024 * 1024, 32).expect("valid json");
    let CValue::Obj(obj) = parsed else {
        panic!("expected JSON object");
    };
    assert_eq!(obj.get("format"), Some(&CValue::Str(REPORT_FORMAT.to_string())));
    assert_eq!(obj.get("passed"), Some(&CValue::Bool(true)));
    assert_eq!(obj.get("findings"), Some(&CValue::Arr(Vec::new())));
}

#[test]
fn bundled_design_tokens_all_themes_and_states_pass() {
    for density in DensityMode::ALL {
        let cfg = ThemeCheckConfig { density, ..ThemeCheckConfig::default() };
        let report = run_theme_check_bundled(&cfg).expect("run bundled theme_check");
        assert!(
            report.passed,
            "expected bundled design/tokens ({}) to pass, got:\n{}",
            density.as_str(),
            report.format_human()
        );
        assert_eq!(report.summary.themes_checked, 4);
        assert_eq!(report.summary.states_checked, 4);
        assert!(report.summary.text_checks > 0);
        assert!(report.summary.focus_checks > 0);
        assert!(report.summary.target_size_checks > 0);
    }

    let output = Command::new(cli_bin())
        .args(["theme-check", "--bundled", "--json"])
        .output()
        .expect("run fid-shell-ci --bundled");
    assert_eq!(output.status.code(), Some(0));
}

// ------------------------------------------------------------------ AC-2 (Low-Contrast Fixture ~3:1 in Light)

#[test]
fn ac2_pkg_low_contrast_light_grey_3_to_1_fails_naming_widget_and_ratio() {
    let pkg_dir = repo_root().join("fixtures/viz/theme/pkg-low-contrast");
    let report = run_theme_check_on_dir(&pkg_dir, &ThemeCheckConfig::default()).expect("run on pkg-low-contrast");

    assert!(!report.passed, "expected AC-2 failure on pkg-low-contrast");
    assert!(!report.findings.is_empty());

    // Every finding in pkg-low-contrast must come strictly from `light` theme, cite 1.4.3,
    // name a concrete panel & widget ID, and measure ~3.0:1 (within 2.9..=3.1).
    let mut panels_seen = BTreeSet::new();
    let mut widgets_seen = BTreeSet::new();
    for f in &report.findings {
        assert_eq!(f.theme, "light", "only light theme should fail in pkg-low-contrast, got {f:?}");
        assert_eq!(f.criterion, CRITERION_TEXT_CONTRAST_AA, "expected criterion 1.4.3, got {f:?}");
        assert_eq!(f.rule, "text-contrast");
        assert!(
            (2.9..=3.1).contains(&f.measured),
            "expected ~3.0:1 measured ratio for {}, got {:.4}",
            f.widget_id,
            f.measured
        );
        assert!(!f.panel.is_empty());
        assert!(f.widget_id.starts_with(&f.panel));
        panels_seen.insert(f.panel.clone());
        widgets_seen.insert(f.widget_id.clone());
    }
    assert!(panels_seen.contains("viz.viewport"), "expected viz.viewport finding, saw {panels_seen:?}");
    assert!(panels_seen.contains("viz.tree"), "expected viz.tree finding, saw {panels_seen:?}");
    assert!(panels_seen.contains("viz.results"), "expected viz.results finding, saw {panels_seen:?}");
    assert!(widgets_seen.contains("viz.viewport/fit_view"), "expected fit_view finding, saw {widgets_seen:?}");
    assert!(widgets_seen.contains("viz.tree/datum_a"), "expected datum_a finding, saw {widgets_seen:?}");
    assert!(widgets_seen.contains("viz.results/val_1"), "expected val_1 finding, saw {widgets_seen:?}");

    // CLI subprocess AC-2 verification: exits 1 and prints theme, widget ID, criterion 1.4.3, and measured ratio.
    let human = Command::new(cli_bin())
        .args(["theme-check", "--package", pkg_dir.to_str().expect("utf8 path")])
        .output()
        .expect("run CLI human on pkg-low-contrast");
    assert_eq!(human.status.code(), Some(1), "expected exit 1 on pkg-low-contrast");
    let stdout = String::from_utf8_lossy(&human.stdout);
    assert!(stdout.contains("theme=light"), "stdout missing theme=light:\n{stdout}");
    assert!(stdout.contains("widget=viz.viewport/fit_view"), "stdout missing widget ID:\n{stdout}");
    assert!(stdout.contains("criterion=1.4.3"), "stdout missing criterion=1.4.3:\n{stdout}");
    assert!(stdout.contains("3.02:1"), "stdout missing measured ratio 3.02:1:\n{stdout}");

    let json_out = Command::new(cli_bin())
        .args(["theme-check", "--package", pkg_dir.to_str().expect("utf8 path"), "--json"])
        .output()
        .expect("run CLI json on pkg-low-contrast");
    assert_eq!(json_out.status.code(), Some(1));
    let parsed = fid_canon::parse_with_limits(json_out.stdout.trim_ascii_end(), 1024 * 1024, 32).expect("valid json");
    let CValue::Obj(obj) = parsed else {
        panic!("expected JSON object");
    };
    assert_eq!(obj.get("passed"), Some(&CValue::Bool(false)));
    match obj.get("findings") {
        Some(CValue::Arr(arr)) => assert!(!arr.is_empty()),
        other => panic!("expected non-empty findings array, got {other:?}"),
    }
}

// ------------------------------------------------------------------ AC-3 (Focus Ring Disabled -> SC 2.4.7)

#[test]
fn ac3_suppressed_focus_ring_fails_citing_sc_2_4_7() {
    let themes = load_pkg_ok_themes(DensityMode::Comfortable);

    // Targeted per-widget suppression on a custom test widget.
    let mut host = make_single_panel_host("test.focus_panel", "panel.test.focus_panel", |ui| {
        use fid_shell::UntrustedText;
        ui.heading("title", UntrustedText::from_content("Focus Panel"), None);
        ui.button("ring_ok", UntrustedText::from_content("Has Ring"), CommandId::parse("view.fit@1").ok(), "enabled");
        ui.button(
            "ring_disabled",
            UntrustedText::from_content("No Ring"),
            CommandId::parse("view.fit@1").ok(),
            "enabled",
        );
    });

    let mut suppress = BTreeSet::new();
    suppress.insert("test.focus_panel/ring_disabled".to_string());
    let cfg = ThemeCheckConfig {
        themes: vec![ThemeId::Light, ThemeId::Dark],
        suppress_focus_widgets: suppress,
        ..ThemeCheckConfig::default()
    };

    let report = run_theme_check_with_host(&mut host, &themes, "test-ac3", &cfg).expect("run AC-3 check");
    assert!(!report.passed, "expected AC-3 failure when focus ring is disabled");
    assert_eq!(report.findings.len(), 2, "expected 1 finding per tested theme, got:\n{}", report.format_human());
    for f in &report.findings {
        assert_eq!(f.panel, "test.focus_panel");
        assert_eq!(f.widget_id, "test.focus_panel/ring_disabled");
        assert_eq!(f.criterion, CRITERION_FOCUS_VISIBLE);
        assert_eq!(f.rule, "focus-visible-missing");
        assert_eq!(f.measured, 0.0);
        assert!(f.detail.contains("0 changed px"), "expected detail to cite 0 changed px: {}", f.detail);
    }

    // Global focus-ring suppression across demo panels catches every focusable interactive widget.
    let mut demo = DockHost::new(1);
    demo.register_demo_panels().expect("register demo panels");
    let global_cfg =
        ThemeCheckConfig { themes: vec![ThemeId::Light], suppress_focus_ring: true, ..ThemeCheckConfig::default() };
    let global_report =
        run_theme_check_with_host(&mut demo, &themes, "demo-no-focus", &global_cfg).expect("run global AC-3");
    assert!(!global_report.passed);
    assert!(global_report.findings.len() >= 5, "expected >= 5 focusable widgets caught");
    assert!(global_report.findings.iter().all(|f| f.criterion == CRITERION_FOCUS_VISIBLE));
}

// ------------------------------------------------------------------ Negative & Boundary Tests

#[test]
fn body_text_3_8_to_1_and_unrounded_4_499_boundary_fail_1_4_3() {
    let mut themes = load_pkg_ok_themes(DensityMode::Comfortable);
    let mut host = make_single_panel_host("test.contrast", "panel.test.contrast", |ui| {
        ui.text(
            "body",
            fid_shell::UntrustedText::from_content("Measured Deviation"),
            UiStyleToken::TextPrimary,
            UiStyleToken::SurfaceBase,
        );
    });

    // 1. ~3.8:1 body text (#828282 on #fcfdff = 3.7758:1)
    let grey_38 = Rgb8::parse_hex("#828282").expect("hex");
    if let Some(light) = themes.get_mut(&ThemeId::Light) {
        light.text_primary = grey_38;
    }
    let cfg = ThemeCheckConfig { themes: vec![ThemeId::Light], ..ThemeCheckConfig::default() };
    let r38 = run_theme_check_with_host(&mut host, &themes, "test-3.8", &cfg).expect("run 3.8:1");
    assert!(!r38.passed);
    let f38 = r38.findings.first().expect("finding");
    assert_eq!(f38.theme, "light");
    assert_eq!(f38.panel, "test.contrast");
    assert_eq!(f38.widget_id, "test.contrast/body");
    assert_eq!(f38.criterion, CRITERION_TEXT_CONTRAST_AA);
    assert!((3.7..=3.9).contains(&f38.measured), "expected ~3.8:1, got {:.4}", f38.measured);

    // 2. Exact unrounded boundary: #777575 on #fcfdff = 4.49939... (< 4.5 MUST FAIL even though
    // 2-decimal rounding is 4.50!).
    let grey_4499 = Rgb8::parse_hex("#777575").expect("hex");
    if let Some(light) = themes.get_mut(&ThemeId::Light) {
        light.text_primary = grey_4499;
    }
    let r4499 = run_theme_check_with_host(&mut host, &themes, "test-4.499", &cfg).expect("run 4.499:1");
    assert!(!r4499.passed, "4.499:1 MUST fail unrounded 4.5:1 comparison");
    let f4499 = r4499.findings.first().expect("finding");
    assert_eq!(f4499.criterion, CRITERION_TEXT_CONTRAST_AA);
    assert!((4.495..4.5).contains(&f4499.measured), "expected unrounded 4.495..4.500, got {:.6}", f4499.measured);

    // 3. Pathological fg == bg (invisible text) fails closed at 1.0:1 citing 1.4.3.
    if let Some(light) = themes.get_mut(&ThemeId::Light) {
        light.text_primary = light.surface_base;
    }
    let r_same = run_theme_check_with_host(&mut host, &themes, "test-fg-eq-bg", &cfg).expect("run fg==bg");
    assert!(!r_same.passed, "fg == bg MUST fail contrast");
    let f_same = r_same.findings.first().expect("finding");
    assert_eq!(f_same.criterion, CRITERION_TEXT_CONTRAST_AA);
    assert!((f_same.measured - 1.0).abs() < 1e-12, "expected 1.0:1, got {}", f_same.measured);

    // 4. Empty themes list fails closed rather than passing vacuously.
    let empty_cfg = ThemeCheckConfig { themes: Vec::new(), ..ThemeCheckConfig::default() };
    assert!(run_theme_check_with_host(&mut host, &themes, "test-empty-themes", &empty_cfg).is_err());
}

#[test]
fn high_contrast_5_5_to_1_fails_1_4_6_even_for_large_text() {
    let mut themes = load_pkg_ok_themes(DensityMode::Comfortable);
    let grey_55 = Rgb8::parse_hex("#686868").expect("hex"); // ~5.48:1 against #fcfdff
    if let Some(hc) = themes.get_mut(&ThemeId::Hc) {
        hc.text_primary = grey_55;
    }

    let mut host = make_single_panel_host("test.hc_large", "panel.test.hc_large", |ui| {
        ui.heading("big_hdr", fid_shell::UntrustedText::from_content("Large High Contrast Heading"), None);
    });
    let mut typo = BTreeMap::new();
    typo.insert("test.hc_large/big_hdr".to_string(), (28.0, 700));
    let cfg = ThemeCheckConfig {
        themes: vec![ThemeId::Hc],
        widget_typography_overrides: typo,
        ..ThemeCheckConfig::default()
    };

    let report = run_theme_check_with_host(&mut host, &themes, "test-hc-5.5", &cfg).expect("run hc 5.5");
    assert!(!report.passed, "5.5:1 large text MUST fail 7.0:1 in high_contrast");
    let f = report.findings.first().expect("finding");
    assert_eq!(f.theme, "high_contrast");
    assert_eq!(f.criterion, CRITERION_TEXT_CONTRAST_AAA);
    assert_eq!(f.required, 7.0);
    assert!((5.3..=5.7).contains(&f.measured), "expected ~5.5:1, got {:.4}", f.measured);
}

#[test]
fn large_text_threshold_passes_3_2_and_fails_2_8_in_light() {
    let mut themes = load_pkg_ok_themes(DensityMode::Comfortable);
    let grey_32 = Rgb8::parse_hex("#8e8e8e").expect("hex"); // ~3.22:1 on #fcfdff
    let grey_28 = Rgb8::parse_hex("#999999").expect("hex"); // ~2.80:1 on #fcfdff

    let mut host = make_single_panel_host("test.large", "panel.test.large", |ui| {
        use fid_shell::UntrustedText;
        ui.text(
            "large_reg",
            UntrustedText::from_content("Large Regular 24px"),
            UiStyleToken::TextPrimary,
            UiStyleToken::SurfaceBase,
        );
        ui.text(
            "large_bold",
            UntrustedText::from_content("Large Bold 19px"),
            UiStyleToken::TextPrimary,
            UiStyleToken::SurfaceBase,
        );
    });

    let mut typo = BTreeMap::new();
    typo.insert("test.large/large_reg".to_string(), (24.0, 400));
    typo.insert("test.large/large_bold".to_string(), (18.67, 700));

    // At 3.22:1 both large text widgets PASS (>= 3.0:1).
    if let Some(light) = themes.get_mut(&ThemeId::Light) {
        light.text_primary = grey_32;
    }
    let cfg = ThemeCheckConfig {
        themes: vec![ThemeId::Light],
        widget_typography_overrides: typo.clone(),
        ..ThemeCheckConfig::default()
    };
    let pass_rep = run_theme_check_with_host(&mut host, &themes, "test-large-pass", &cfg).expect("run 3.2 large");
    assert!(pass_rep.passed, "expected 3.2:1 large text to pass, got:\n{}", pass_rep.format_human());

    // Same 3.22:1 color at 23.0px regular / 18.0px bold is normal text -> FAILS 4.5:1!
    let mut normal_typo = BTreeMap::new();
    normal_typo.insert("test.large/large_reg".to_string(), (23.0, 400));
    normal_typo.insert("test.large/large_bold".to_string(), (18.0, 700));
    let normal_cfg = ThemeCheckConfig {
        themes: vec![ThemeId::Light],
        widget_typography_overrides: normal_typo,
        ..ThemeCheckConfig::default()
    };
    let normal_fail =
        run_theme_check_with_host(&mut host, &themes, "test-below-large", &normal_cfg).expect("run below-large");
    assert!(!normal_fail.passed);
    assert!(normal_fail.findings.iter().all(|f| f.criterion == CRITERION_TEXT_CONTRAST_AA && f.required == 4.5));

    // At 2.80:1 both large text widgets FAIL (< 3.0:1) citing 1.4.3.
    if let Some(light) = themes.get_mut(&ThemeId::Light) {
        light.text_primary = grey_28;
    }
    let fail_rep = run_theme_check_with_host(&mut host, &themes, "test-large-fail", &cfg).expect("run 2.8 large");
    assert!(!fail_rep.passed);
    assert!(fail_rep.findings.iter().all(|f| f.criterion == CRITERION_TEXT_CONTRAST_AA && f.required == 3.0));
    assert!(fail_rep.findings.iter().all(|f| (2.7..=2.9).contains(&f.measured)));
}

#[test]
fn low_contrast_focus_ring_fails_1_4_11_and_invisible_ring_fails_2_4_7() {
    let mut themes = load_pkg_ok_themes(DensityMode::Comfortable);
    let mut host = make_single_panel_host("test.ring_contrast", "panel.test.ring_contrast", |ui| {
        ui.button(
            "action",
            fid_shell::UntrustedText::from_content("Inspect"),
            CommandId::parse("view.fit@1").ok(),
            "enabled",
        );
    });

    // 1. Visible ring at ~1.8:1 against SurfaceRaised (#f1f4f8 -> #c2c5ca ~ 1.65..1.85:1).
    let low_ring = Rgb8::parse_hex("#babec4").expect("hex");
    if let Some(light) = themes.get_mut(&ThemeId::Light) {
        light.focus_ring = low_ring;
    }
    let cfg = ThemeCheckConfig { themes: vec![ThemeId::Light], ..ThemeCheckConfig::default() };
    let rep = run_theme_check_with_host(&mut host, &themes, "test-ring-1.8", &cfg).expect("run low focus ring");
    assert!(!rep.passed);
    assert_eq!(rep.findings.len(), 1, "expected 1 focus contrast finding, got:\n{}", rep.format_human());
    let f = &rep.findings[0];
    assert_eq!(f.widget_id, "test.ring_contrast/action");
    assert_eq!(f.criterion, CRITERION_NON_TEXT_CONTRAST);
    assert_eq!(f.rule, "focus-indicator-contrast");
    assert!(f.measured > 1.0 && f.measured < 3.0, "expected low contrast in (1, 3), got {:.4}", f.measured);

    // 2. Focus ring identical to parent panel SurfaceRaised -> 0 changed px -> SC 2.4.7!
    if let Some(light) = themes.get_mut(&ThemeId::Light) {
        light.focus_ring = light.surface_raised;
    }
    let invis = run_theme_check_with_host(&mut host, &themes, "test-ring-invisible", &cfg).expect("run invisible ring");
    assert!(!invis.passed);
    assert_eq!(invis.findings.len(), 1);
    assert_eq!(invis.findings[0].criterion, CRITERION_FOCUS_VISIBLE);
    assert_eq!(invis.findings[0].rule, "focus-visible-missing");
}

#[test]
fn undersized_interactive_targets_fail_2_5_8_desktop_and_shop_floor() {
    let themes = load_pkg_ok_themes(DensityMode::Comfortable);
    let mut host = make_single_panel_host("test.target", "panel.test.target", |ui| {
        ui.button(
            "tiny_btn",
            fid_shell::UntrustedText::from_content("OK"),
            CommandId::parse("view.fit@1").ok(),
            "enabled",
        );
    });

    // 1. Desktop 16x16 fails light (pkg-ok min = 36 px) citing 2.5.8.
    let mut sizes = BTreeMap::new();
    sizes.insert("test.target/tiny_btn".to_string(), (16.0, 16.0));
    let desktop_cfg =
        ThemeCheckConfig { themes: vec![ThemeId::Light], unclamped_widget_sizes: sizes, ..ThemeCheckConfig::default() };
    let rep_desktop =
        run_theme_check_with_host(&mut host, &themes, "test-16x16", &desktop_cfg).expect("run 16x16 desktop");
    assert!(!rep_desktop.passed);
    let target_findings: Vec<_> =
        rep_desktop.findings.iter().filter(|f| f.criterion == CRITERION_TARGET_SIZE).collect();
    assert_eq!(target_findings.len(), 1, "expected 1 SC 2.5.8 finding, got:\n{}", rep_desktop.format_human());
    assert_eq!(target_findings[0].widget_id, "test.target/tiny_btn");
    assert_eq!(target_findings[0].measured, 16.0);
    assert_eq!(target_findings[0].required, 36.0);
    assert!(target_findings[0].detail.contains("16.0x16.0 px"));

    // 2. 40x40 passes desktop light (>= 36 px) but FAILS shop_floor (< 52 px) citing 2.5.8!
    let mut floor_sizes = BTreeMap::new();
    floor_sizes.insert("test.target/tiny_btn".to_string(), (40.0, 40.0));
    let floor_cfg = ThemeCheckConfig {
        themes: vec![ThemeId::Light, ThemeId::Floor],
        unclamped_widget_sizes: floor_sizes,
        ..ThemeCheckConfig::default()
    };
    let rep_floor = run_theme_check_with_host(&mut host, &themes, "test-40x40", &floor_cfg).expect("run 40x40");
    assert!(!rep_floor.passed);
    let f258: Vec<_> = rep_floor.findings.iter().filter(|f| f.criterion == CRITERION_TARGET_SIZE).collect();
    assert_eq!(f258.len(), 1, "expected only shop_floor to fail 40x40, got:\n{}", rep_floor.format_human());
    assert_eq!(f258[0].theme, "shop_floor");
    assert_eq!(f258[0].measured, 40.0);
    assert_eq!(f258[0].required, 52.0);
}

#[test]
fn custom_panel_status_chips_and_hover_disabled_states_render_token_pixels() {
    let themes = load_pkg_ok_themes(DensityMode::Comfortable);
    let mut host = make_single_panel_host("test.controls", "panel.test.controls", |ui| {
        use fid_shell::UntrustedText;
        ui.heading("hdr", UntrustedText::from_content("Controls"), None);
        ui.status_chip(
            "st_ok",
            "[OK]",
            UntrustedText::from_content("CONFORMS"),
            UiStyleToken::StatusConforms,
            UiStyleToken::SurfaceRaised,
        );
        ui.status_chip(
            "st_bad",
            "[X]",
            UntrustedText::from_content("NONCONFORMS"),
            UiStyleToken::StatusNonconforms,
            UiStyleToken::SurfaceRaised,
        );
        ui.status_chip(
            "st_stale",
            "[~]",
            UntrustedText::from_content("STALE"),
            UiStyleToken::StatusStale,
            UiStyleToken::SurfaceRaised,
        );
        ui.ax_action(
            "act_go",
            UntrustedText::from_content("Run"),
            CommandId::parse("view.fit@1").expect("cmd"),
            "enabled",
        );
        ui.ax_action_disabled(
            "act_off",
            UntrustedText::from_content("Locked"),
            CommandId::parse("view.fit@1").expect("cmd"),
            "disabled",
        );
        ui.ax_checkbox("chk_grid", UntrustedText::from_content("Show Grid"), CheckedState::True, None, None);
    });

    let rep = run_theme_check_with_host(&mut host, &themes, "test-controls", &ThemeCheckConfig::default())
        .expect("run custom controls check");
    assert!(rep.passed, "expected custom controls panel to pass all 4 themes x 4 states:\n{}", rep.format_human());

    // Prove Hover and Disabled states actually alter rendered foreground/background token pixels.
    let light = themes.get(&ThemeId::Light).expect("light");
    let scale_ctx = PanelScaleContext::from_tokens(light, EffectiveScale::IDENTITY, MotionPolicy::STANDARD);
    let normal_f = render_panels_headless(
        &mut host,
        light,
        scale_ctx,
        &PanelRenderOptions { state: WidgetRenderState::Normal, ..PanelRenderOptions::default() },
    )
    .expect("render normal");
    let hover_f = render_panels_headless(
        &mut host,
        light,
        scale_ctx,
        &PanelRenderOptions { state: WidgetRenderState::Hover, ..PanelRenderOptions::default() },
    )
    .expect("render hover");
    let disabled_f = render_panels_headless(
        &mut host,
        light,
        scale_ctx,
        &PanelRenderOptions { state: WidgetRenderState::Disabled, ..PanelRenderOptions::default() },
    )
    .expect("render disabled");

    assert_ne!(normal_f.rgba, hover_f.rgba, "Hover frame must differ from Normal frame");
    assert_ne!(normal_f.rgba, disabled_f.rgba, "Disabled frame must differ from Normal frame");
    let hover_meta = hover_f.widgets.get("test.controls/act_go").expect("hover meta");
    assert_eq!(hover_meta.fg_rgb, light.brand_on_accent.to_array());
    let dis_meta = disabled_f.widgets.get("test.controls/act_go").expect("disabled meta");
    assert_eq!(dis_meta.fg_rgb, light.text_muted.to_array());
    assert!(!disabled_f.inspection.get_str("test.controls/act_go").expect("insp node").enabled);
}

// ------------------------------------------------------------------ CLI Exit Codes, Determinism & WCAG Math

#[test]
fn cli_exits_2_on_missing_or_corrupt_package_and_bad_flags() {
    let missing = repo_root().join("fixtures/viz/theme/does-not-exist-pkg");
    let bad_alias = repo_root().join("fixtures/viz/theme/pkg-bad-alias");

    for args in [
        vec!["theme-check", "--package", missing.to_str().expect("utf8")],
        vec!["theme-check", "--package", bad_alias.to_str().expect("utf8")],
        vec!["theme-check", "--unknown-flag"],
        vec!["theme-check", "--package", bad_alias.to_str().expect("utf8"), "--bundled"],
        vec!["theme-check", "--density", "ultra-dense"],
        vec!["unknown-subcommand"],
    ] {
        let out = Command::new(cli_bin()).args(&args).output().expect("spawn CLI");
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for args {args:?}, got {:?}, stderr={}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn cli_json_output_is_byte_identical_across_consecutive_runs() {
    for pkg_rel in ["fixtures/viz/theme/pkg-ok", "fixtures/viz/theme/pkg-low-contrast"] {
        let pkg = repo_root().join(pkg_rel);
        let run1 = Command::new(cli_bin())
            .args(["theme-check", "--package", pkg.to_str().expect("utf8"), "--json"])
            .output()
            .expect("run 1");
        let run2 = Command::new(cli_bin())
            .args(["theme-check", "--package", pkg.to_str().expect("utf8"), "--json"])
            .output()
            .expect("run 2");
        assert_eq!(run1.status.code(), run2.status.code());
        assert_eq!(run1.stdout, run2.stdout, "JSON output must be byte-identical across runs for {pkg_rel}");
    }
}

#[test]
fn wcag_math_and_classification_match_exact_reference_vectors() {
    assert!((wcag_contrast_ratio([0, 0, 0], [255, 255, 255]) - 21.0).abs() < 1e-12);
    assert!((wcag_contrast_ratio([255, 255, 255], [0, 0, 0]) - 21.0).abs() < 1e-12);
    assert!((wcag_contrast_ratio([90, 120, 150], [90, 120, 150]) - 1.0).abs() < 1e-12);

    let pass_aa = wcag_contrast_ratio([0x76, 0x76, 0x76], [0xff, 0xff, 0xff]);
    let fail_aa = wcag_contrast_ratio([0x77, 0x77, 0x77], [0xff, 0xff, 0xff]);
    assert!(pass_aa >= 4.5, "#767676 on #ffffff must be >= 4.5, got {pass_aa}");
    assert!(fail_aa < 4.5, "#777777 on #ffffff must be < 4.5, got {fail_aa}");

    let sym_a = wcag_contrast_ratio([0x1f, 0x5f, 0xa8], [0xfc, 0xfd, 0xff]);
    let sym_b = wcag_contrast_ratio([0xfc, 0xfd, 0xff], [0x1f, 0x5f, 0xa8]);
    assert!((sym_a - sym_b).abs() < 1e-12);

    assert!(is_large_text(24.0, 400));
    assert!(!is_large_text(23.9, 400));
    assert!(is_large_text(18.67, 700));
    assert!(!is_large_text(18.67, 600));
    assert!(!is_large_text(f32::NAN, 700));

    assert_eq!(required_text_contrast(ThemeId::Hc, 32.0, 700), (7.0, "1.4.6"));
    assert_eq!(required_text_contrast(ThemeId::Light, 24.0, 400), (3.0, "1.4.3"));
    assert_eq!(required_text_contrast(ThemeId::Light, 15.0, 400), (4.5, "1.4.3"));
}

#[test]
fn palette_panel_passes_theme_check_all_themes_and_states() {
    use fid_shell::{
        CatalogUiText, CommandPalette, ContextGeneration, PaletteIndex, PaletteScope, RecencyList,
        StaticPreconditionEvaluator, DEFAULT_MAX_VISIBLE_ROWS,
    };
    use std::sync::{Arc, Mutex};

    let themes = load_pkg_ok_themes(DensityMode::Comfortable);
    let manifest_bytes = std::fs::read(repo_root().join("fixtures/viz/palette/manifest-200.json")).expect("manifest");
    let scope = PaletteScope::for_namespaces(["align", "project", "view"]);
    let index = PaletteIndex::from_manifest_bytes(&manifest_bytes, &scope).expect("palette index");
    let ui_text = CatalogUiText::bundled_english();

    let mut eval = StaticPreconditionEvaluator::new();
    eval.disable(CommandId::parse("align.run_bestfit@1").expect("cmd"), "precondition.align.requires_selection");

    let mut palette = CommandPalette::new(index, RecencyList::new());
    palette.open(ContextGeneration::new(1), &eval, &ui_text);
    palette.set_query("bestfit");

    let mut host = DockHost::new(1);
    host.register(CommandPalette::panel_decl(Arc::new(Mutex::new(palette)), DEFAULT_MAX_VISIBLE_ROWS).expect("decl"))
        .expect("register palette panel");

    let report = run_theme_check_with_host(&mut host, &themes, "palette-panel", &ThemeCheckConfig::default())
        .expect("run theme_check on palette panel");
    assert!(
        report.passed,
        "expected PalettePanel to pass all 4 themes x 4 states with 0 findings:\n{}",
        report.format_human()
    );
    assert_eq!(report.summary.themes_checked, 4);
    assert_eq!(report.summary.states_checked, 4);
    assert_eq!(report.summary.panels_checked, 1);
}

#[test]
fn command_form_passes_theme_check_all_themes_states_and_densities() {
    use fid_shell::{CatalogUiText, CommandForm, PaletteIndex, PaletteScope, QuantityCatalog};
    use std::sync::{Arc, Mutex};

    let manifest_bytes = std::fs::read(repo_root().join("fixtures/viz/palette/manifest-200.json")).expect("manifest");
    let scope = PaletteScope::for_namespaces(["align", "datum"]);
    let index = PaletteIndex::from_manifest_bytes(&manifest_bytes, &scope).expect("palette index");
    let cat = QuantityCatalog::geo_frame();
    let ui_text = CatalogUiText::bundled_english();

    // Form 1: align.run_rps@1 with nested repeatable array items + valid quantity/entity inputs.
    let rps_def = index.get(&CommandId::parse("align.run_rps@1").expect("cmd")).expect("align.run_rps");
    let mut rps_form = CommandForm::from_command_def(rps_def, cat.clone()).expect("rps form");
    for i in 0..3 {
        let idx = rps_form.add_array_item("points").expect("add item");
        rps_form.set_entity_ref(&format!("points/{idx}/id"), format!("el-{i}"), Some("element")).expect("set id");
        rps_form.set_text(&format!("points/{idx}/limit"), "0.250").expect("set limit");
    }
    let _ = rps_form.validate(&ui_text, None, None).expect("valid rps form");

    // Form 2: align.run_bestfit@1 in invalid inline-error state (UnitKindMismatch).
    let bf_def = index.get(&CommandId::parse("align.run_bestfit@1").expect("cmd")).expect("align.run_bestfit");
    let mut bf_form = CommandForm::from_command_def(bf_def, cat).expect("bestfit form");
    bf_form.set_text("tolerance", "12.3450").expect("set tol");
    bf_form.set_unit("tolerance", "deg").expect("set deg");
    assert!(bf_form.validate(&ui_text, None, None).is_err());

    for density in [DensityMode::Comfortable, DensityMode::Compact] {
        let themes = load_pkg_ok_themes(density);
        let config = ThemeCheckConfig { density, ..ThemeCheckConfig::default() };

        for (label, form) in [("rps-valid", rps_form.clone()), ("bestfit-error", bf_form.clone())] {
            let mut host = DockHost::new(1);
            host.register(CommandForm::panel_decl(Arc::new(Mutex::new(form))).expect("decl"))
                .expect("register form panel");
            let report =
                run_theme_check_with_host(&mut host, &themes, label, &config).expect("run theme_check on CommandForm");
            assert!(
                report.passed,
                "expected CommandForm ({label}, {density:?}) to pass all 4 themes x 4 states with 0 findings:\n{}",
                report.format_human()
            );
            assert_eq!(report.summary.themes_checked, 4);
            assert_eq!(report.summary.states_checked, 4);
            assert_eq!(report.summary.panels_checked, 1);
        }
    }
}

#[test]
fn status_bar_passes_theme_check_all_themes_states_and_densities() {
    use fid_shell::{
        CapabilityTier, DisplayUnits, PointRasterPath, PrimitiveCounts, RecIndicator, RenderBackend, RenderInfo,
        StatusBar, TransparencyPath,
    };
    use fid_types::Digest;
    use std::sync::{Arc, Mutex};

    // 1. Populated status bar with all 3 interactive digest-copy buttons, reduced LOD marker, and active recording.
    let mut populated = StatusBar::new();
    let _ = populated.apply_kernel_digest(Some(Digest::from_bytes([0x1a; 32])));
    let _ = populated.apply_manifest_digest(Some(Digest::from_bytes([0x2b; 32])));
    let _ = populated.apply_journal_head(Some(Digest::from_bytes([0x3c; 32])));
    let _ = populated.apply_display_units(Some(DisplayUnits::metric_default()));
    let info = RenderInfo {
        tier: CapabilityTier::T0,
        backend: RenderBackend::Vulkan,
        adapter: "Reference Vulkan GPU".to_string(),
        driver: "Mesa 25.0".to_string(),
        point_raster: PointRasterPath::Compute64,
        transparency: TransparencyPath::Wboit,
        frame_budget_ms: 16,
        mem_budget_bytes: 512 * 1024 * 1024,
        points: PrimitiveCounts { displayed: 96_000, total: 1_000_000 },
        triangles: PrimitiveCounts { displayed: 12, total: 12 },
    };
    let _ = populated.apply_render_info(&info, 0);
    let _ = populated.apply_recording(RecIndicator::active("rec-theme-01", 83, false));
    let _ = populated.acknowledge_recording_announcement();

    // 2. Unavailable sources state (`RendererNotReady` / unset sources).
    let unavailable = StatusBar::new();

    // 3. Hidden bar while recording active -> floating recording chip only (`AC-3`).
    let mut floating_rec = StatusBar::new();
    let _ = floating_rec.apply_recording(RecIndicator::active("rec-float-01", 42, true));
    let _ = floating_rec.acknowledge_recording_announcement();
    assert!(!floating_rec.request_hide());

    for density in [DensityMode::Comfortable, DensityMode::Compact] {
        let themes = load_pkg_ok_themes(density);
        let config = ThemeCheckConfig { density, ..ThemeCheckConfig::default() };

        for (label, bar) in [
            ("statbar-populated", populated.clone()),
            ("statbar-unavailable", unavailable.clone()),
            ("statbar-floating-rec", floating_rec.clone()),
        ] {
            let mut host = DockHost::new(1);
            host.register(StatusBar::panel_decl(Arc::new(Mutex::new(bar))).expect("statbar panel_decl"))
                .expect("register status bar panel");
            let report =
                run_theme_check_with_host(&mut host, &themes, label, &config).expect("run theme_check on StatusBar");
            assert!(
                report.passed,
                "expected StatusBar ({label}, {density:?}) to pass all 4 themes x 4 states with 0 findings:\n{}",
                report.format_human()
            );
            assert_eq!(report.summary.themes_checked, 4);
            assert_eq!(report.summary.states_checked, 4);
            assert_eq!(report.summary.panels_checked, 1);
        }
    }
}

#[test]
fn layouts_builtin_pass_theme_check_all_themes_states_and_densities() {
    use fid_shell::{built_in_layouts, LayoutCatalog, ScreenConfig};

    let builtins = built_in_layouts().expect("built_in_layouts");
    assert_eq!(builtins.len(), 3);
    let catalog = LayoutCatalog::new_with_builtins().expect("LayoutCatalog");
    let screen = ScreenConfig::default_reference();

    for density in [DensityMode::Comfortable, DensityMode::Compact] {
        let themes = load_pkg_ok_themes(density);
        let config = ThemeCheckConfig { density, ..ThemeCheckConfig::default() };

        for layout in &builtins {
            let mut host = DockHost::new(1);
            host.register_demo_panels().expect("register demo panels");
            let plan = catalog.plan_apply(&host, &screen, &layout.id).expect("plan built-in layout");
            let applied = LayoutCatalog::apply_to_host(&mut host, &plan).expect("apply built-in layout");
            assert!(applied.skipped.is_empty(), "built-in layout {} skipped panels: {:?}", layout.id, applied.skipped);
            assert_eq!(host.open_panel_ids().len(), 3);

            let report = run_theme_check_with_host(&mut host, &themes, layout.id.as_str(), &config)
                .expect("run theme_check on built-in role layout");
            assert!(
                report.passed,
                "expected built-in layout {} ({density:?}) to pass all 4 themes x 4 states with 0 findings:\n{}",
                layout.id,
                report.format_human()
            );
            assert_eq!(report.summary.themes_checked, 4);
            assert_eq!(report.summary.states_checked, 4);
            assert_eq!(report.summary.panels_checked, 3);
            assert!(report.findings.is_empty());
        }
    }
}

#[test]
fn problems_panel_passes_theme_check_all_themes_states_and_densities() {
    use fid_shell::{
        Args, FixContext, FixService, Problem, ProblemDiagnostic, ProblemEntityId, ProblemSeverity, ProblemSource,
        ProblemsPanel, ReasonCode, StateKind,
    };
    use std::sync::{Arc, Mutex};

    let cat_path = repo_root().join("fixtures/flow/fixes/catalogue-valid.json");
    let valid_service = Arc::new(FixService::from_file(&cat_path).expect("load catalogue-valid.json"));

    // 1. Populated panel covering all 4 severities (Error bus failure, Warning catalogued NOT_DECIDABLE
    // with 1-activation fix buttons, Stale summary, Info diagnostic).
    let mut populated = ProblemsPanel::new(Arc::clone(&valid_service));
    let _ = populated
        .push_problem(Problem::new(
            ProblemSeverity::Error,
            Some(ProblemEntityId::parse("datum-a").expect("entity")),
            ReasonCode::parse("bus.validation_error").expect("reason"),
            MessageId::parse("problems.msg.bus_error").expect("msg"),
            Args::new()
                .with_text("command", "align.run_321@1")
                .with_text("code", "validation_error")
                .with_text("detail", "insufficient datum points"),
            ProblemSource::BusError,
            FixContext::new().with_entity_id("datum-a"),
            None,
            false,
        ))
        .expect("push bus error");
    let _ = populated
        .push_catalogued_state(
            ProblemSeverity::Warning,
            Some(ProblemEntityId::parse("char-pos-001").expect("entity")),
            ReasonCode::parse("decide.rule_missing").expect("reason"),
            StateKind::NotDecidable,
            None,
            FixContext::new().with_characteristic_id("char-pos-001"),
        )
        .expect("push not_decidable");
    populated.set_stale_count(3);
    let _ = populated
        .push_diagnostic(
            ProblemSeverity::Info,
            None,
            ProblemDiagnostic::new("diag.hint", "inspector", "review tolerance table"),
        )
        .expect("push info diagnostic");

    // 2. Degraded catalogue state (REQ-002 / AC-2): corrupt JSON still lists problems + "No fix available"
    // + catalogue load error banner.
    let mut degraded = ProblemsPanel::from_catalogue_bytes_or_degraded("corrupt-catalogue.json", b"{not valid json");
    let _ = degraded
        .push_catalogued_state(
            ProblemSeverity::Warning,
            Some(ProblemEntityId::parse("char-pos-002").expect("entity")),
            ReasonCode::parse("decide.rule_missing").expect("reason"),
            StateKind::NotDecidable,
            None,
            FixContext::new().with_characteristic_id("char-pos-002"),
        )
        .expect("push degraded not_decidable");

    // 3. Empty state ("No problems").
    let empty = ProblemsPanel::new(valid_service);

    for density in [DensityMode::Comfortable, DensityMode::Compact] {
        let themes = load_pkg_ok_themes(density);
        let config = ThemeCheckConfig { density, ..ThemeCheckConfig::default() };

        for (label, panel) in [
            ("problems-populated", populated.clone()),
            ("problems-degraded-catalogue", degraded.clone()),
            ("problems-empty", empty.clone()),
        ] {
            let mut host = DockHost::new(1);
            host.register(ProblemsPanel::panel_decl(Arc::new(Mutex::new(panel))).expect("problems panel_decl"))
                .expect("register problems panel");
            let report = run_theme_check_with_host(&mut host, &themes, label, &config)
                .expect("run theme_check on ProblemsPanel");
            assert!(
                report.passed,
                "expected ProblemsPanel ({label}, {density:?}) to pass all 4 themes x 4 states with 0 findings:\n{}",
                report.format_human()
            );
            assert_eq!(report.summary.themes_checked, 4);
            assert_eq!(report.summary.states_checked, 4);
            assert_eq!(report.summary.panels_checked, 1);
            assert!(report.findings.is_empty());
        }
    }
}

#[test]
fn results_panel_passes_theme_check_all_themes_states_and_densities() {
    use fid_shell::{ResultOutcome, ResultsPanel};
    use std::sync::{Arc, Mutex};

    let all_rows = ResultsPanel::load_fixture_file(&repo_root().join("fixtures/viz/results-500/results-500.json"))
        .expect("load results-500.json");
    let pick = |balloons: &[u32]| -> Vec<_> {
        balloons.iter().map(|b| all_rows.iter().find(|r| r.balloon() == *b).expect("curated row").clone()).collect()
    };

    // 1. CONFORMS ASME + AC-6 INDETERMINATE guard-band sparkbar + AC-3 NOT_DECIDABLE (1-activation fixes).
    let mut outcomes_a = ResultsPanel::with_shipped_fixes();
    outcomes_a.set_rows(pick(&[1, 2, 3])).expect("set outcomes_a");

    // 2. AC-2 RESULTS_ONLY claimed + NONCONFORMS provisional + STALE (zero outcome leak).
    let mut outcomes_b = ResultsPanel::with_shipped_fixes();
    outcomes_b.set_rows(pick(&[4, 11, 18])).expect("set outcomes_b");

    // 3. UEC-0 + NOT_EVALUATED + declared/uncharacterized input + degraded fix catalogue.
    let mut degraded = ResultsPanel::from_catalogue_bytes_or_degraded("corrupt-results-cat.json", b"{not valid json");
    degraded.set_rows(pick(&[13, 20, 22])).expect("set edge rows");

    // 4. Empty filtered state ("No results match the current filter" + active filter toggle + Clear Filters).
    let mut empty_filtered = outcomes_a.clone();
    empty_filtered.set_outcome_filter(Some(ResultOutcome::NotEvaluated));
    assert_eq!(empty_filtered.filtered_len(), 0);

    for density in [DensityMode::Comfortable, DensityMode::Compact] {
        let themes = load_pkg_ok_themes(density);
        let config = ThemeCheckConfig { density, ..ThemeCheckConfig::default() };

        for (label, panel) in [
            ("results-outcomes-a", outcomes_a.clone()),
            ("results-outcomes-b", outcomes_b.clone()),
            ("results-uec0-and-degraded", degraded.clone()),
            ("results-empty-filtered", empty_filtered.clone()),
        ] {
            let mut host = DockHost::new(1);
            host.register(ResultsPanel::panel_decl_capped(Arc::new(Mutex::new(panel)), 3).expect("results panel_decl"))
                .expect("register results panel");
            let report =
                run_theme_check_with_host(&mut host, &themes, label, &config).expect("run theme_check on ResultsPanel");
            assert!(
                report.passed,
                "expected ResultsPanel ({label}, {density:?}) to pass all 4 themes x 4 states with 0 findings:\n{}",
                report.format_human()
            );
            assert_eq!(report.summary.themes_checked, 4);
            assert_eq!(report.summary.states_checked, 4);
            assert_eq!(report.summary.panels_checked, 1);
            assert!(report.findings.is_empty());
        }
    }
}
