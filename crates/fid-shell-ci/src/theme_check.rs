//! Headless rendered WCAG 2.2 contrast, focus-visible, and interactive target-size checks per
//! theme and widget state (`VIZ.SHELL.THEME.CHECK`, `REQ-001`..`REQ-004`, `AC-1`..`AC-3`).
//!
//! Cites WCAG 2.2 criteria strictly by criterion number (`1.4.3`, `1.4.6`, `2.4.7`, `1.4.11`,
//! `2.5.8`) without reproducing copyrighted standards text (`CONSTITUTION §5`).

use fid_canon::CValue;
use fid_design_pkg::FORMAT_ID as DESIGN_PACKAGE_FORMAT_ID;
use fid_shell::{
    render_panels_headless, theme_min_target_logical_px, DensityMode, DockHost, EffectiveScale, HeadlessRenderFrame,
    MotionPolicy, PanelRenderOptions, PanelScaleContext, ShellError, ThemeId, ThemeTokens, TokenPackage,
    WidgetRenderState,
};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

/// Canonical report format identifier emitted by [`ThemeCheckReport::to_cvalue`].
pub const REPORT_FORMAT: &str = "theme-check-report@1";

/// WCAG 2.2 criterion numbers cited by findings (criterion numbers only, zero WCAG prose).
pub const CRITERION_TEXT_CONTRAST_AA: &str = "1.4.3";
pub const CRITERION_TEXT_CONTRAST_AAA: &str = "1.4.6";
pub const CRITERION_NON_TEXT_CONTRAST: &str = "1.4.11";
pub const CRITERION_FOCUS_VISIBLE: &str = "2.4.7";
pub const CRITERION_TARGET_SIZE: &str = "2.5.8";

/// Required minimum WCAG 2.2 contrast ratio for normal body text (`light`/`dark`/`shop_floor`).
pub const MIN_CONTRAST_NORMAL_TEXT: f64 = 4.5;
/// Required minimum WCAG 2.2 contrast ratio for large text (`light`/`dark`/`shop_floor`).
pub const MIN_CONTRAST_LARGE_TEXT: f64 = 3.0;
/// Required minimum WCAG 2.2 contrast ratio for all text in `high_contrast`.
pub const MIN_CONTRAST_HIGH_CONTRAST: f64 = 7.0;
/// Required minimum WCAG 2.2 contrast ratio for focus indicators against adjacent colors.
pub const MIN_CONTRAST_FOCUS_INDICATOR: f64 = 3.0;

/// Large-text font-size threshold in px (`18 pt` regular at 96 DPI).
pub const LARGE_TEXT_REGULAR_PX: f32 = 24.0;
/// Large-text bold font-size threshold in px (`14 pt` bold at 96 DPI).
pub const LARGE_TEXT_BOLD_PX: f32 = 18.67;
/// Minimum CSS font weight classified as bold.
pub const BOLD_FONT_WEIGHT: u16 = 700;

/// Typed errors returned when [`run_theme_check_on_dir`] / [`run_theme_check_bundled`] cannot
/// execute (CLI exit code `2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeCheckError {
    /// Token package directory was missing, unreadable, invalid, or had unresolved aliases.
    PackageLoad { path: String, detail: String },
    /// A requested built-in theme was absent from the loaded token package.
    MissingTheme { theme: String },
    /// Headless panel rendering or `AxTree`/`InspectionTree` construction failed.
    Render(String),
    /// Canonical JSON encoding failed.
    Serialize(String),
}

impl fmt::Display for ThemeCheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PackageLoad { path, detail } => {
                write!(f, "failed to load {DESIGN_PACKAGE_FORMAT_ID} package {path:?}: {detail}")
            }
            Self::MissingTheme { theme } => write!(f, "token package missing theme {theme:?}"),
            Self::Render(msg) => write!(f, "headless render error: {msg}"),
            Self::Serialize(msg) => write!(f, "canonical JSON serialization error: {msg}"),
        }
    }
}

impl std::error::Error for ThemeCheckError {}

impl From<ShellError> for ThemeCheckError {
    fn from(value: ShellError) -> Self {
        Self::Render(value.to_string())
    }
}

/// Configuration for running [`theme_check`](self).
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeCheckConfig {
    /// Spacing/target-size density mode (`comfortable` by default).
    pub density: DensityMode,
    /// Built-in themes to audit (defaults to all 4 themes in [`ThemeId::ALL`]).
    pub themes: Vec<ThemeId>,
    /// Global focus-ring suppression hook strictly for `AC-3` (`2.4.7`) negative testing.
    pub suppress_focus_ring: bool,
    /// Per-widget focus-ring suppression set for targeted `AC-3` (`2.4.7`) negative testing.
    pub suppress_focus_widgets: BTreeSet<String>,
    /// Optional explicit `(width_px, height_px)` override per widget ID strictly for `2.5.8`
    /// negative testing of undersized interactive controls.
    pub unclamped_widget_sizes: BTreeMap<String, (f32, f32)>,
    /// Optional explicit `(font_size_px, font_weight)` override per widget ID.
    pub widget_typography_overrides: BTreeMap<String, (f32, u16)>,
}

impl Default for ThemeCheckConfig {
    fn default() -> Self {
        Self {
            density: DensityMode::Comfortable,
            themes: ThemeId::ALL.to_vec(),
            suppress_focus_ring: false,
            suppress_focus_widgets: BTreeSet::new(),
            unclamped_widget_sizes: BTreeMap::new(),
            widget_typography_overrides: BTreeMap::new(),
        }
    }
}

/// One deterministic accessibility finding (`REQ-VIZ.SHELL.THEME.CHECK-004`).
///
/// Names the theme, interaction state, panel, widget ID, WCAG 2.2 criterion number (only),
/// rule identifier, measured value, required threshold, and diagnostic detail.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeCheckFinding {
    pub theme: String,
    pub state: String,
    pub panel: String,
    pub widget_id: String,
    pub criterion: String,
    pub rule: String,
    pub measured: f64,
    pub required: f64,
    pub detail: String,
}

impl ThemeCheckFinding {
    /// Formats a single concise human-readable line naming theme, panel, widget ID, criterion,
    /// and measured value (`REQ-VIZ.SHELL.THEME.CHECK-004`).
    pub fn format_line(&self) -> String {
        let measured_str = if self.rule == "focus-visible-missing" {
            "0 changed px".to_string()
        } else if self.criterion == CRITERION_TARGET_SIZE {
            format!("{:.1} px (min {:.1} px)", self.measured, self.required)
        } else {
            format!("{:.2}:1 (min {:.1}:1)", self.measured, self.required)
        };
        format!(
            "FAIL theme={} state={} panel={} widget={} criterion={} rule={} measured={} -- {}",
            self.theme, self.state, self.panel, self.widget_id, self.criterion, self.rule, measured_str, self.detail
        )
    }

    /// Canonical RFC 8785 [`CValue`] object representation (`D1`).
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("criterion".to_string(), CValue::Str(self.criterion.clone()));
        m.insert("detail".to_string(), CValue::Str(self.detail.clone()));
        m.insert("measured".to_string(), CValue::Num(round4(self.measured)));
        m.insert("panel".to_string(), CValue::Str(self.panel.clone()));
        m.insert("required".to_string(), CValue::Num(round4(self.required)));
        m.insert("rule".to_string(), CValue::Str(self.rule.clone()));
        m.insert("state".to_string(), CValue::Str(self.state.clone()));
        m.insert("theme".to_string(), CValue::Str(self.theme.clone()));
        m.insert("widget_id".to_string(), CValue::Str(self.widget_id.clone()));
        CValue::Obj(m)
    }

    fn sort_cmp(&self, other: &Self) -> Ordering {
        (&self.theme, &self.state, &self.panel, &self.widget_id, &self.criterion, &self.rule, &self.detail).cmp(&(
            &other.theme,
            &other.state,
            &other.panel,
            &other.widget_id,
            &other.criterion,
            &other.rule,
            &other.detail,
        ))
    }
}

/// Coverage counters proving real headless checks executed across themes, states, panels, and widgets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThemeCheckSummary {
    pub themes_checked: usize,
    pub states_checked: usize,
    pub panels_checked: usize,
    pub widgets_checked: usize,
    pub text_checks: usize,
    pub focus_checks: usize,
    pub target_size_checks: usize,
    pub findings_count: usize,
}

impl ThemeCheckSummary {
    fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("findings_count".to_string(), CValue::Num(self.findings_count as f64));
        m.insert("focus_checks".to_string(), CValue::Num(self.focus_checks as f64));
        m.insert("panels_checked".to_string(), CValue::Num(self.panels_checked as f64));
        m.insert("states_checked".to_string(), CValue::Num(self.states_checked as f64));
        m.insert("target_size_checks".to_string(), CValue::Num(self.target_size_checks as f64));
        m.insert("text_checks".to_string(), CValue::Num(self.text_checks as f64));
        m.insert("themes_checked".to_string(), CValue::Num(self.themes_checked as f64));
        m.insert("widgets_checked".to_string(), CValue::Num(self.widgets_checked as f64));
        CValue::Obj(m)
    }
}

/// Complete deterministic report emitted by `theme_check` (`D1`).
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeCheckReport {
    pub format: String,
    pub source: String,
    pub density: String,
    pub passed: bool,
    pub summary: ThemeCheckSummary,
    pub findings: Vec<ThemeCheckFinding>,
}

impl ThemeCheckReport {
    /// Canonical RFC 8785 [`CValue`] document (`theme-check-report@1`).
    pub fn to_cvalue(&self) -> CValue {
        let mut root = BTreeMap::new();
        root.insert("density".to_string(), CValue::Str(self.density.clone()));
        root.insert(
            "findings".to_string(),
            CValue::Arr(self.findings.iter().map(ThemeCheckFinding::to_cvalue).collect()),
        );
        root.insert("format".to_string(), CValue::Str(self.format.clone()));
        root.insert("passed".to_string(), CValue::Bool(self.passed));
        root.insert("source".to_string(), CValue::Str(self.source.clone()));
        root.insert("summary".to_string(), self.summary.to_cvalue());
        CValue::Obj(root)
    }

    /// Canonical RFC 8785 JSON UTF-8 string (`D1`).
    pub fn to_canonical_json(&self) -> Result<String, ThemeCheckError> {
        let bytes =
            fid_canon::to_canonical_bytes(&self.to_cvalue()).map_err(|e| ThemeCheckError::Serialize(e.to_string()))?;
        String::from_utf8(bytes).map_err(|e| ThemeCheckError::Serialize(e.to_string()))
    }

    /// Concise human-readable output naming every finding's theme, panel, widget ID, criterion,
    /// and measured value.
    pub fn format_human(&self) -> String {
        let status = if self.passed { "PASS" } else { "FAIL" };
        let mut out = format!(
            "theme-check {status} source={} density={} themes={} states={} panels={} widgets={} text_checks={} focus_checks={} target_checks={} findings={}\n",
            self.source,
            self.density,
            self.summary.themes_checked,
            self.summary.states_checked,
            self.summary.panels_checked,
            self.summary.widgets_checked,
            self.summary.text_checks,
            self.summary.focus_checks,
            self.summary.target_size_checks,
            self.summary.findings_count
        );
        for f in &self.findings {
            out.push_str(&f.format_line());
            out.push('\n');
        }
        out
    }
}

// ------------------------------------------------------------------ WCAG 2.2 Math (Pure Safe Rust)

/// IEC 61966-2-1 sRGB channel linearisation (`u8` `0..=255` -> linear `[0.0, 1.0]`).
pub fn srgb_channel_to_linear(channel: u8) -> f64 {
    let c = f64::from(channel) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG 2.2 relative luminance `L = 0.2126*R + 0.7152*G + 0.0722*B`.
pub fn relative_luminance(rgb: [u8; 3]) -> f64 {
    0.2126 * srgb_channel_to_linear(rgb[0])
        + 0.7152 * srgb_channel_to_linear(rgb[1])
        + 0.0722 * srgb_channel_to_linear(rgb[2])
}

/// Exact unrounded WCAG 2.2 contrast ratio `(L_hi + 0.05) / (L_lo + 0.05)` in `[1.0, 21.0]`.
pub fn wcag_contrast_ratio(fg: [u8; 3], bg: [u8; 3]) -> f64 {
    let l1 = relative_luminance(fg);
    let l2 = relative_luminance(bg);
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

/// Returns `true` when `(font_size_px, font_weight)` qualifies as WCAG 2.2 large text
/// (`>= 24.0 px` regular or `>= 18.67 px` with weight `>= 700`).
pub fn is_large_text(font_size_px: f32, font_weight: u16) -> bool {
    if !font_size_px.is_finite() {
        return false;
    }
    font_size_px >= LARGE_TEXT_REGULAR_PX || (font_size_px >= LARGE_TEXT_BOLD_PX && font_weight >= BOLD_FONT_WEIGHT)
}

/// Returns `(required_ratio, wcag_criterion_number)` for text in `theme`.
///
/// `ThemeId::Hc` requires `7.0:1` for all text (`"1.4.6"`). `Light`, `Dark`, and `Floor` require
/// `3.0:1` for large text and `4.5:1` for normal text (`"1.4.3"`).
pub fn required_text_contrast(theme: ThemeId, font_size_px: f32, font_weight: u16) -> (f64, &'static str) {
    match theme {
        ThemeId::Hc => (MIN_CONTRAST_HIGH_CONTRAST, CRITERION_TEXT_CONTRAST_AAA),
        ThemeId::Light | ThemeId::Dark | ThemeId::Floor => {
            if is_large_text(font_size_px, font_weight) {
                (MIN_CONTRAST_LARGE_TEXT, CRITERION_TEXT_CONTRAST_AA)
            } else {
                (MIN_CONTRAST_NORMAL_TEXT, CRITERION_TEXT_CONTRAST_AA)
            }
        }
    }
}

// ------------------------------------------------------------------ Public Entry Points

/// Runs `theme_check` against a `fid-design-package@1` directory on disk using the demo panels
/// across all configured themes and all 4 widget states (`AC-1`, `AC-2`).
pub fn run_theme_check_on_dir(pkg_dir: &Path, config: &ThemeCheckConfig) -> Result<ThemeCheckReport, ThemeCheckError> {
    let source = pkg_dir.display().to_string();
    let (pkg, _diags) = TokenPackage::load_from_dir(pkg_dir)
        .map_err(|e| ThemeCheckError::PackageLoad { path: source.clone(), detail: e.to_string() })?;
    run_theme_check_on_package(&pkg, &source, config)
}

/// Runs `theme_check` against the compile-time bundled `design/tokens` package using the demo panels.
pub fn run_theme_check_bundled(config: &ThemeCheckConfig) -> Result<ThemeCheckReport, ThemeCheckError> {
    let pkg = TokenPackage::try_bundled()
        .map_err(|e| ThemeCheckError::PackageLoad { path: "bundled".to_string(), detail: e.to_string() })?;
    run_theme_check_on_package(&pkg, "bundled", config)
}

/// Runs `theme_check` against an already-loaded [`TokenPackage`] using the demo panels.
pub fn run_theme_check_on_package(
    pkg: &TokenPackage,
    source: &str,
    config: &ThemeCheckConfig,
) -> Result<ThemeCheckReport, ThemeCheckError> {
    let mut host = DockHost::new(1);
    host.register_demo_panels().map_err(|e| ThemeCheckError::Render(e.to_string()))?;
    let themes = pkg.themes_for_density(config.density);
    run_theme_check_with_host(&mut host, &themes, source, config)
}

/// Runs `theme_check` on an arbitrary [`DockHost`] (demo panels and/or custom test panels) against
/// explicit per-theme [`ThemeTokens`] maps on the deterministic software adapter.
pub fn run_theme_check_with_host(
    host: &mut DockHost,
    themes: &BTreeMap<ThemeId, ThemeTokens>,
    source: &str,
    config: &ThemeCheckConfig,
) -> Result<ThemeCheckReport, ThemeCheckError> {
    if config.themes.is_empty() {
        return Err(ThemeCheckError::Render("theme_check requires at least one theme".to_string()));
    }
    let mut findings: Vec<ThemeCheckFinding> = Vec::new();
    let mut summary = ThemeCheckSummary::default();
    let mut seen_panels: BTreeSet<String> = BTreeSet::new();
    let mut seen_widgets: BTreeSet<String> = BTreeSet::new();
    let mut states_seen: BTreeSet<WidgetRenderState> = BTreeSet::new();

    for &theme_id in &config.themes {
        let Some(tokens) = themes.get(&theme_id) else {
            return Err(ThemeCheckError::MissingTheme { theme: theme_id.setting_str().to_string() });
        };
        summary.themes_checked = summary.themes_checked.saturating_add(1);

        // 100% scale (OsScaleFactor::ONE, UiScale::PCT_100) per REQ-003.
        let scale_ctx = PanelScaleContext::from_tokens(tokens, EffectiveScale::IDENTITY, MotionPolicy::STANDARD);

        // Render and audit Normal state first (also serves as unfocused baseline for focus diff
        // and 100%-scale target-size inspection).
        let normal_opts = render_options_for_state(config, WidgetRenderState::Normal, None);
        let normal_frame = render_panels_headless(host, tokens, scale_ctx, &normal_opts)?;
        states_seen.insert(WidgetRenderState::Normal);
        record_coverage(&normal_frame, &mut seen_panels, &mut seen_widgets);

        audit_text_contrast(&normal_frame, tokens, &mut summary, &mut findings);
        audit_target_sizes(&normal_frame, tokens, &mut summary, &mut findings);

        // Audit Hover, Focus, and Disabled states for text contrast (`REQ-001`).
        for state in [WidgetRenderState::Hover, WidgetRenderState::Focus, WidgetRenderState::Disabled] {
            let state_opts = render_options_for_state(config, state, None);
            let frame = render_panels_headless(host, tokens, scale_ctx, &state_opts)?;
            states_seen.insert(state);
            record_coverage(&frame, &mut seen_panels, &mut seen_widgets);
            audit_text_contrast(&frame, tokens, &mut summary, &mut findings);
        }

        // Audit focus indicator presence & >= 3:1 adjacent contrast for every keyboard-focusable
        // interactive widget (`REQ-002`, `AC-3`).
        let focus_targets: Vec<String> = normal_frame
            .inspection
            .nodes
            .iter()
            .filter(|n| n.enabled && n.interactive && n.keyboard_focusable)
            .map(|n| n.id.as_str().to_string())
            .collect();

        for widget_id in focus_targets {
            let focus_opts = render_options_for_state(config, WidgetRenderState::Focus, Some(widget_id.clone()));
            let focused_frame = render_panels_headless(host, tokens, scale_ctx, &focus_opts)?;
            audit_focus_indicator(&normal_frame, &focused_frame, &widget_id, tokens, &mut summary, &mut findings);
        }
    }

    findings.sort_by(ThemeCheckFinding::sort_cmp);

    summary.states_checked = states_seen.len();
    summary.panels_checked = seen_panels.len();
    summary.widgets_checked = seen_widgets.len();
    summary.findings_count = findings.len();

    Ok(ThemeCheckReport {
        format: REPORT_FORMAT.to_string(),
        source: source.to_string(),
        density: config.density.as_str().to_string(),
        passed: findings.is_empty(),
        summary,
        findings,
    })
}

fn render_options_for_state(
    config: &ThemeCheckConfig,
    state: WidgetRenderState,
    focused_widget: Option<String>,
) -> PanelRenderOptions {
    PanelRenderOptions {
        state,
        focused_widget,
        suppress_focus_ring: config.suppress_focus_ring,
        suppress_focus_widgets: config.suppress_focus_widgets.clone(),
        unclamped_widget_sizes: config.unclamped_widget_sizes.clone(),
        widget_typography_overrides: config.widget_typography_overrides.clone(),
    }
}

fn record_coverage(
    frame: &HeadlessRenderFrame,
    seen_panels: &mut BTreeSet<String>,
    seen_widgets: &mut BTreeSet<String>,
) {
    for meta in frame.widgets.values() {
        seen_panels.insert(meta.panel_id.clone());
        seen_widgets.insert(meta.widget_id.clone());
    }
}

// ------------------------------------------------------------------ Pixel-Sampled Audits

fn audit_text_contrast(
    frame: &HeadlessRenderFrame,
    tokens: &ThemeTokens,
    summary: &mut ThemeCheckSummary,
    findings: &mut Vec<ThemeCheckFinding>,
) {
    for node in &frame.inspection.nodes {
        let Some(meta) = frame.widgets.get(node.id.as_str()) else {
            continue;
        };
        if !meta.has_text {
            continue;
        }
        summary.text_checks = summary.text_checks.saturating_add(1);

        let (required, criterion) = required_text_contrast(tokens.id, meta.font_size_px, meta.font_weight);

        // Inset 2 px inside InspectionNode.bounds to skip 1 px borders cleanly.
        let bx0 = clamp_f64_to_u32((node.bounds.x() + 2.0).floor(), frame.width);
        let by0 = clamp_f64_to_u32((node.bounds.y() + 2.0).floor(), frame.height);
        let bx1 = clamp_f64_to_u32((node.bounds.x() + node.bounds.width() - 2.0).ceil(), frame.width);
        let by1 = clamp_f64_to_u32((node.bounds.y() + node.bounds.height() - 2.0).ceil(), frame.height);

        let mut fg_count = 0u32;
        let mut bg_count = 0u32;
        let mut hist_r = [0u32; 256];
        let mut hist_g = [0u32; 256];
        let mut hist_b = [0u32; 256];

        if bx1 > bx0 && by1 > by0 {
            for py in by0..by1 {
                for px in bx0..bx1 {
                    if let Some(rgb) = frame.pixel_rgb(px, py) {
                        if rgb == meta.fg_rgb {
                            fg_count = fg_count.saturating_add(1);
                        } else {
                            hist_r[usize::from(rgb[0])] = hist_r[usize::from(rgb[0])].saturating_add(1);
                            hist_g[usize::from(rgb[1])] = hist_g[usize::from(rgb[1])].saturating_add(1);
                            hist_b[usize::from(rgb[2])] = hist_b[usize::from(rgb[2])].saturating_add(1);
                            bg_count = bg_count.saturating_add(1);
                        }
                    }
                }
            }
        }

        if fg_count == 0 {
            findings.push(ThemeCheckFinding {
                theme: tokens.id.setting_str().to_string(),
                state: frame.state.as_str().to_string(),
                panel: meta.panel_id.clone(),
                widget_id: node.id.as_str().to_string(),
                criterion: criterion.to_string(),
                rule: "text-contrast".to_string(),
                measured: 1.0,
                required,
                detail: format!(
                    "0 rendered glyph pixels matching fg {} inside inset inspection bounds",
                    format_rgb_hex(meta.fg_rgb)
                ),
            });
            continue;
        }

        let Some(med_bg) = median_rgb_from_hists(&hist_r, &hist_g, &hist_b, bg_count) else {
            findings.push(ThemeCheckFinding {
                theme: tokens.id.setting_str().to_string(),
                state: frame.state.as_str().to_string(),
                panel: meta.panel_id.clone(),
                widget_id: node.id.as_str().to_string(),
                criterion: criterion.to_string(),
                rule: "text-contrast".to_string(),
                measured: 1.0,
                required,
                detail: format!(
                    "fg {} matches background (0 distinct background pixels inside inspection bounds)",
                    format_rgb_hex(meta.fg_rgb)
                ),
            });
            continue;
        };

        // Exact unrounded f64 threshold comparison (4.499 < 4.5 fails).
        let ratio = wcag_contrast_ratio(meta.fg_rgb, med_bg);
        if ratio < required {
            findings.push(ThemeCheckFinding {
                theme: tokens.id.setting_str().to_string(),
                state: frame.state.as_str().to_string(),
                panel: meta.panel_id.clone(),
                widget_id: node.id.as_str().to_string(),
                criterion: criterion.to_string(),
                rule: "text-contrast".to_string(),
                measured: ratio,
                required,
                detail: format!(
                    "fg {} on median bg {} = {:.2}:1 (< {:.1}:1, {:.1}px w{})",
                    format_rgb_hex(meta.fg_rgb),
                    format_rgb_hex(med_bg),
                    ratio,
                    required,
                    meta.font_size_px,
                    meta.font_weight
                ),
            });
        }
    }
}

fn audit_focus_indicator(
    unfocused: &HeadlessRenderFrame,
    focused: &HeadlessRenderFrame,
    widget_id: &str,
    tokens: &ThemeTokens,
    summary: &mut ThemeCheckSummary,
    findings: &mut Vec<ThemeCheckFinding>,
) {
    summary.focus_checks = summary.focus_checks.saturating_add(1);

    let Some(node) = focused.inspection.get_str(widget_id) else {
        findings.push(ThemeCheckFinding {
            theme: tokens.id.setting_str().to_string(),
            state: WidgetRenderState::Focus.as_str().to_string(),
            panel: widget_panel_id(widget_id),
            widget_id: widget_id.to_string(),
            criterion: CRITERION_FOCUS_VISIBLE.to_string(),
            rule: "focus-visible-missing".to_string(),
            measured: 0.0,
            required: MIN_CONTRAST_FOCUS_INDICATOR,
            detail: "focused widget absent from InspectionTree (0 changed px)".to_string(),
        });
        return;
    };

    let panel = focused.widgets.get(widget_id).map_or_else(|| node.id.panel_id().to_string(), |m| m.panel_id.clone());

    let wx0 = node.bounds.x().round() as i64;
    let wy0 = node.bounds.y().round() as i64;
    let wx1 = (node.bounds.x() + node.bounds.width()).round() as i64;
    let wy1 = (node.bounds.y() + node.bounds.height()).round() as i64;

    let max_w = i64::from(focused.width.min(unfocused.width));
    let max_h = i64::from(focused.height.min(unfocused.height));

    // Diff the 2 px outer focus-ring band around InspectionNode.bounds.
    let band_x0 = (wx0 - 2).clamp(0, max_w);
    let band_y0 = (wy0 - 2).clamp(0, max_h);
    let band_x1 = (wx1 + 2).clamp(0, max_w);
    let band_y1 = (wy1 + 2).clamp(0, max_h);

    let mut changed_px = 0u32;
    let mut changed_colors: BTreeMap<[u8; 3], u32> = BTreeMap::new();

    for py in band_y0..band_y1 {
        for px in band_x0..band_x1 {
            if px >= wx0 && px < wx1 && py >= wy0 && py < wy1 {
                continue;
            }
            let (Ok(ux), Ok(uy)) = (u32::try_from(px), u32::try_from(py)) else {
                continue;
            };
            if let (Some(f_rgb), Some(u_rgb)) = (focused.pixel_rgb(ux, uy), unfocused.pixel_rgb(ux, uy)) {
                if f_rgb != u_rgb {
                    changed_px = changed_px.saturating_add(1);
                    let entry = changed_colors.entry(f_rgb).or_insert(0);
                    *entry = entry.saturating_add(1);
                }
            }
        }
    }

    if changed_px == 0 {
        findings.push(ThemeCheckFinding {
            theme: tokens.id.setting_str().to_string(),
            state: WidgetRenderState::Focus.as_str().to_string(),
            panel,
            widget_id: widget_id.to_string(),
            criterion: CRITERION_FOCUS_VISIBLE.to_string(),
            rule: "focus-visible-missing".to_string(),
            measured: 0.0,
            required: MIN_CONTRAST_FOCUS_INDICATOR,
            detail: "focused vs unfocused pixel diff found 0 changed px in 2 px focus-ring band".to_string(),
        });
        return;
    }

    // Dominant changed color (deterministic tie-break via BTreeMap ascending order).
    let mut ring_rgb = [0u8; 3];
    let mut best_count = 0u32;
    for (&rgb, &count) in &changed_colors {
        if count > best_count {
            best_count = count;
            ring_rgb = rgb;
        }
    }

    // Sample adjacent outer 1 px background ring just outside the 2 px focus ring in the unfocused frame.
    let adj_x0 = (wx0 - 3).clamp(0, max_w);
    let adj_y0 = (wy0 - 3).clamp(0, max_h);
    let adj_x1 = (wx1 + 3).clamp(0, max_w);
    let adj_y1 = (wy1 + 3).clamp(0, max_h);

    let mut hist_r = [0u32; 256];
    let mut hist_g = [0u32; 256];
    let mut hist_b = [0u32; 256];
    let mut adj_count = 0u32;

    for py in adj_y0..adj_y1 {
        for px in adj_x0..adj_x1 {
            if px >= wx0 - 2 && px < wx1 + 2 && py >= wy0 - 2 && py < wy1 + 2 {
                continue;
            }
            let (Ok(ux), Ok(uy)) = (u32::try_from(px), u32::try_from(py)) else {
                continue;
            };
            if let Some(rgb) = unfocused.pixel_rgb(ux, uy) {
                hist_r[usize::from(rgb[0])] = hist_r[usize::from(rgb[0])].saturating_add(1);
                hist_g[usize::from(rgb[1])] = hist_g[usize::from(rgb[1])].saturating_add(1);
                hist_b[usize::from(rgb[2])] = hist_b[usize::from(rgb[2])].saturating_add(1);
                adj_count = adj_count.saturating_add(1);
            }
        }
    }

    let Some(adj_bg) = median_rgb_from_hists(&hist_r, &hist_g, &hist_b, adj_count) else {
        findings.push(ThemeCheckFinding {
            theme: tokens.id.setting_str().to_string(),
            state: WidgetRenderState::Focus.as_str().to_string(),
            panel,
            widget_id: widget_id.to_string(),
            criterion: CRITERION_NON_TEXT_CONTRAST.to_string(),
            rule: "focus-indicator-contrast".to_string(),
            measured: 1.0,
            required: MIN_CONTRAST_FOCUS_INDICATOR,
            detail: "unable to sample adjacent outer background pixels around focus ring".to_string(),
        });
        return;
    };

    // Exact unrounded f64 threshold comparison (< 3.0 fails).
    let ratio = wcag_contrast_ratio(ring_rgb, adj_bg);
    if ratio < MIN_CONTRAST_FOCUS_INDICATOR {
        findings.push(ThemeCheckFinding {
            theme: tokens.id.setting_str().to_string(),
            state: WidgetRenderState::Focus.as_str().to_string(),
            panel,
            widget_id: widget_id.to_string(),
            criterion: CRITERION_NON_TEXT_CONTRAST.to_string(),
            rule: "focus-indicator-contrast".to_string(),
            measured: ratio,
            required: MIN_CONTRAST_FOCUS_INDICATOR,
            detail: format!(
                "focus ring {} vs adjacent bg {} = {:.2}:1 (< {:.1}:1, {} changed px)",
                format_rgb_hex(ring_rgb),
                format_rgb_hex(adj_bg),
                ratio,
                MIN_CONTRAST_FOCUS_INDICATOR,
                changed_px
            ),
        });
    }
}

fn audit_target_sizes(
    frame: &HeadlessRenderFrame,
    tokens: &ThemeTokens,
    summary: &mut ThemeCheckSummary,
    findings: &mut Vec<ThemeCheckFinding>,
) {
    let required = theme_min_target_logical_px(tokens);
    for node in &frame.inspection.nodes {
        if !node.interactive {
            continue;
        }
        summary.target_size_checks = summary.target_size_checks.saturating_add(1);

        let w = node.bounds.width();
        let h = node.bounds.height();
        let min_dim = w.min(h);
        if min_dim < required {
            let panel = frame
                .widgets
                .get(node.id.as_str())
                .map_or_else(|| node.id.panel_id().to_string(), |m| m.panel_id.clone());
            findings.push(ThemeCheckFinding {
                theme: tokens.id.setting_str().to_string(),
                state: WidgetRenderState::Normal.as_str().to_string(),
                panel,
                widget_id: node.id.as_str().to_string(),
                criterion: CRITERION_TARGET_SIZE.to_string(),
                rule: "target-size-minimum".to_string(),
                measured: min_dim,
                required,
                detail: format!(
                    "interactive target {w:.1}x{h:.1} px (min {min_dim:.1} px < {required:.1} px at 100% scale)"
                ),
            });
        }
    }
}

// ------------------------------------------------------------------ Helpers

fn clamp_f64_to_u32(v: f64, limit: u32) -> u32 {
    if !v.is_finite() || v <= 0.0 {
        0
    } else if v >= f64::from(limit) {
        limit
    } else {
        v as u32
    }
}

fn median_from_hist(hist: &[u32; 256], count: u32) -> Option<u8> {
    if count == 0 {
        return None;
    }
    let target_lo = (count - 1) / 2;
    let target_hi = count / 2;
    let mut acc = 0u32;
    let mut lo_val = 0u8;
    let mut got_lo = false;
    for (v, &c) in hist.iter().enumerate() {
        if c == 0 {
            continue;
        }
        acc = acc.saturating_add(c);
        if !got_lo && acc > target_lo {
            lo_val = v as u8;
            got_lo = true;
        }
        if acc > target_hi {
            let hi_val = v as u8;
            return Some(((u16::from(lo_val) + u16::from(hi_val)) / 2) as u8);
        }
    }
    Some(lo_val)
}

fn median_rgb_from_hists(hist_r: &[u32; 256], hist_g: &[u32; 256], hist_b: &[u32; 256], count: u32) -> Option<[u8; 3]> {
    Some([median_from_hist(hist_r, count)?, median_from_hist(hist_g, count)?, median_from_hist(hist_b, count)?])
}

fn format_rgb_hex(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

fn round4(v: f64) -> f64 {
    if !v.is_finite() {
        0.0
    } else {
        let r = (v * 10_000.0).round() / 10_000.0;
        if r == 0.0 {
            0.0
        } else {
            r
        }
    }
}

fn widget_panel_id(widget_id: &str) -> String {
    widget_id.split('/').next().unwrap_or(widget_id).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wcag_reference_vectors_exact() {
        let bw = wcag_contrast_ratio([0, 0, 0], [255, 255, 255]);
        assert!((bw - 21.0).abs() < 1e-12, "black/white expected 21.0, got {bw}");
        assert!((wcag_contrast_ratio([128, 128, 128], [128, 128, 128]) - 1.0).abs() < 1e-12);

        // Classic WCAG AA threshold boundary: #767676 on #ffffff >= 4.5, #777777 on #ffffff < 4.5.
        let pass_grey = wcag_contrast_ratio([0x76, 0x76, 0x76], [0xff, 0xff, 0xff]);
        let fail_grey = wcag_contrast_ratio([0x77, 0x77, 0x77], [0xff, 0xff, 0xff]);
        assert!((4.5..4.55).contains(&pass_grey), "expected #767676/#ffffff >= 4.5, got {pass_grey}");
        assert!((4.45..4.5).contains(&fail_grey), "expected #777777/#ffffff < 4.5, got {fail_grey}");
    }

    #[test]
    fn median_histogram_handles_odd_even_and_empty() {
        let empty = [0u32; 256];
        assert_eq!(median_from_hist(&empty, 0), None);

        let mut odd = [0u32; 256];
        odd[10] = 1;
        odd[20] = 1;
        odd[200] = 1;
        assert_eq!(median_from_hist(&odd, 3), Some(20));

        let mut even = [0u32; 256];
        even[10] = 2;
        even[20] = 2;
        assert_eq!(median_from_hist(&even, 4), Some(15));
    }
}
