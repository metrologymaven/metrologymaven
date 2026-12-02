//! Real rendered UI artifact auditor (`fid-northstar audit-ui <artifact-dir>`).
//!
//! Audits exported headless RGBA8 frames, 2D layout trees, Machado (2009) CVD status pairs,
//! AccessKit accessibility trees (canonical `fid-northstar`, `gpui-fast 0.1.20` / `gpui-pre 0.3.15`
//! `window.debug_a11y_tree_json()`, and raw `accesskit 0.24.1` / `0.25.2` `TreeUpdate` + flat tuple
//! formats), and optional 3D callout layouts out-of-process with strict path containment,
//! bounded I/O, anti-gaming guards, and D0 byte-exact canonical reporting.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use fid_canon::{digest_bytes, parse_with_budget, to_canonical_bytes, CValue};

use crate::p2_visual::{
    audit_callouts_3d, audit_layout, audit_rgba_frame, audit_status_cvd, composite_rgba_over, parse_hex_rgb, Callout3d,
    LayoutBox, Rect2d, Rgb8, RgbaImage, StatusCvdPair, TextProbeRegion, MIN_CVD_DELTA_E_FLOOR,
    MIN_CVD_DELTA_E_MOONSHOT,
};
use crate::p4_ergonomics::{audit_a11y_tree, A11yNode};
use crate::targets::{round2, NorthStarError, MAX_CONFIG_BYTES};

/// Schema version for `manifest.json` and `audit-ui.json`.
pub const AUDIT_UI_SCHEMA: u32 = 1;
/// Maximum JSON artifact size accepted (4 MiB).
pub const MAX_AUDIT_JSON_BYTES: usize = MAX_CONFIG_BYTES;
/// Maximum JSON nesting depth accepted (`<= fid_canon::MAX_DEPTH`).
pub const MAX_AUDIT_JSON_DEPTH: usize = 64;
/// Maximum JSON elements accepted by `fid_canon::parse_with_budget`.
pub const MAX_AUDIT_JSON_ELEMENTS: usize = 1_000_000;
/// Maximum raw RGBA8 frame buffer size accepted (64 MiB).
pub const MAX_RGBA_BYTES: usize = 64 * 1024 * 1024;
/// Maximum frames permitted in a single UI artifact manifest.
pub const MAX_FRAMES_PER_MANIFEST: usize = 256;
/// Required scale percentages for a complete 4x4 theme-by-scale matrix (`VIZ.SHELL.SPKGPUI` AC-4).
pub const REQUIRED_MATRIX_SCALES: [u16; 4] = [75, 100, 150, 200];
/// Allowed user scale percentages (`VIZ.SHELL.THEME.SCALE` REQ-001).
pub const ALLOWED_SCALES: [u16; 6] = [75, 100, 125, 150, 175, 200];
/// Maximum allowable 3D callout leader crossing percentage floor (`benchmarks/targets.toml`).
pub const MAX_CALLOUT_CROSSING_FLOOR_PCT: f64 = 5.0;
/// Maximum absolute pixel coordinate accepted in 2D layout boxes and 3D callouts.
///
/// At `|v| <= 1e7`, IEEE-754 `f64` ULP is `< 2e-9` and 2D orientation cross-products
/// (`<= (2e7)^2 = 4e14`) remain strictly finite with zero precision absorption or `Inf - Inf` NaN.
pub const MAX_COORD_ABS: f64 = 1.0e7;

/// Maximum exact safe integer in IEEE-754 `f64` (`2^53 - 1`, `Number.MAX_SAFE_INTEGER`).
///
/// Both `2^53` (`9007199254740992`) and `2^53 + 1` (`9007199254740993`, which rounds to `2^53`
/// under ties-to-even) are rejected so numeric JSON IDs remain strictly injective.
const MAX_SAFE_JSON_INT: f64 = 9_007_199_254_740_991.0;

/// AccessKit `Action` bit positions (`accesskit 0.24.1` / `0.25.2`).
const ACTION_CLICK: u32 = 1 << 0;
const ACTION_FOCUS: u32 = 1 << 1;
const ACTION_COLLAPSE: u32 = 1 << 3;
const ACTION_EXPAND: u32 = 1 << 4;
const ACTION_CUSTOM: u32 = 1 << 5;
const ACTION_DECREMENT: u32 = 1 << 6;
const ACTION_INCREMENT: u32 = 1 << 7;
const ACTION_REPLACE_SELECTED_TEXT: u32 = 1 << 10;
const ACTION_SET_VALUE: u32 = 1 << 20;
const ACTION_SHOW_CONTEXT_MENU: u32 = 1 << 21;
const INTERACTIVE_ACTION_MASK: u32 = ACTION_CLICK
    | ACTION_FOCUS
    | ACTION_COLLAPSE
    | ACTION_EXPAND
    | ACTION_CUSTOM
    | ACTION_DECREMENT
    | ACTION_INCREMENT
    | ACTION_REPLACE_SELECTED_TEXT
    | ACTION_SET_VALUE
    | ACTION_SHOW_CONTEXT_MENU;
const VALID_ACTIONS_MASK: u32 = (1u32 << 22) - 1;

/// AccessKit `Flag` bit positions (`accesskit 0.24.1` / `0.25.2`).
const FLAG_HIDDEN: u32 = 1 << 0;
const FLAG_MULTISELECTABLE: u32 = 1 << 1;
const FLAG_REQUIRED: u32 = 1 << 2;
const FLAG_BUSY: u32 = 1 << 4;
const FLAG_MODAL: u32 = 1 << 6;
const FLAG_READ_ONLY: u32 = 1 << 8;
const FLAG_DISABLED: u32 = 1 << 9;
const VALID_FLAGS_MASK: u32 = (1u32 << 18) - 1;

/// Required AccessKit semantic roles verified by `audit-ui`.
const REQUIRED_A11Y_ROLES: [&str; 6] = ["Tree", "TreeItem", "Table", "RowHeader", "ColumnHeader", "Cell"];

/// Canonical theme identifier matching `design/tokens/themes/*.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ThemeId {
    Light,
    Dark,
    Hc,
    Floor,
}

impl ThemeId {
    pub const ALL: [Self; 4] = [Self::Light, Self::Dark, Self::Hc, Self::Floor];

    /// Parses canonical names (`light`, `dark`, `hc`, `floor`) and spec aliases
    /// (`high-contrast`, `high_contrast`, `shop-floor`, `shop_floor`).
    pub fn parse(s: &str) -> Result<Self, NorthStarError> {
        match s {
            "light" => Ok(Self::Light),
            "dark" => Ok(Self::Dark),
            "hc" | "high-contrast" | "high_contrast" => Ok(Self::Hc),
            "floor" | "shop-floor" | "shop_floor" => Ok(Self::Floor),
            other => Err(NorthStarError::new(
                "NS-CONFIG",
                format!("unknown theme '{}'; expected light, dark, hc, or floor", sanitize_err_label(other)),
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::Hc => "hc",
            Self::Floor => "floor",
        }
    }
}

/// Probe region semantic kind controlling per-theme WCAG and APCA contrast floors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeKind {
    Text,
    LargeText,
    NonText,
}

impl ProbeKind {
    pub fn parse(s: &str) -> Result<Self, NorthStarError> {
        match s {
            "text" => Ok(Self::Text),
            "large-text" => Ok(Self::LargeText),
            "non-text" => Ok(Self::NonText),
            other => Err(NorthStarError::new(
                "NS-CONFIG",
                format!(
                    "unknown probe kind/tag '{}'; expected 'text', 'large-text', or 'non-text'",
                    sanitize_err_label(other)
                ),
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::LargeText => "large-text",
            Self::NonText => "non-text",
        }
    }

    /// Mandatory anti-gaming WCAG 2.2 floor for `(self, theme)`.
    pub fn mandatory_wcag_floor(self, theme: ThemeId) -> f64 {
        match (theme, self) {
            (ThemeId::Hc, Self::Text | Self::LargeText) => 7.0,
            (_, Self::Text) => 4.5,
            (_, Self::LargeText | Self::NonText) => 3.0,
        }
    }

    /// Default WCAG 2.2 threshold when omitted in the manifest.
    pub fn default_wcag(self, theme: ThemeId) -> f64 {
        self.mandatory_wcag_floor(theme)
    }

    /// Mandatory anti-gaming APCA `|Lc|` floor for `(self, theme)`.
    pub fn mandatory_apca_floor(self, theme: ThemeId) -> f64 {
        match (theme, self) {
            (ThemeId::Hc, Self::Text) => 75.0,
            (ThemeId::Hc, Self::LargeText) => 60.0,
            (_, Self::Text | Self::LargeText) => 45.0,
            (_, Self::NonText) => 0.0,
        }
    }

    /// Default APCA `|Lc|` threshold when omitted in the manifest.
    pub fn default_apca(self, theme: ThemeId) -> f64 {
        match (theme, self) {
            (ThemeId::Hc, Self::Text | Self::LargeText) => 75.0,
            (_, Self::Text) => 60.0,
            (_, Self::LargeText) => 45.0,
            (_, Self::NonText) => 0.0,
        }
    }
}

/// Detected AccessKit tree wire format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum A11yInputFormat {
    Canonical,
    GpuiDebug,
    AccessKitTreeUpdate,
}

impl A11yInputFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Canonical => "canonical",
            Self::GpuiDebug => "gpui-debug",
            Self::AccessKitTreeUpdate => "accesskit-tree-update",
        }
    }
}

/// Options controlling `audit_ui_dir` execution.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AuditUiOptions {
    /// When true, require all 16 `ThemeId::ALL x [75, 100, 150, 200]` cells plus complete layout coverage.
    pub require_matrix: bool,
}

/// High-level category for a UI audit finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FindingCategory {
    Vis,
    Lay,
    Cvd,
    A11y,
}

impl FindingCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vis => "vis",
            Self::Lay => "lay",
            Self::Cvd => "cvd",
            Self::A11y => "a11y",
        }
    }
}

/// One deterministic perceptual, layout, CVD, or AccessKit violation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditUiFinding {
    pub category: FindingCategory,
    pub code: &'static str,
    pub subject: String,
    pub detail: String,
}

/// Summary row for one audited RGBA8 frame.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameAuditSummary {
    pub id: String,
    pub theme: ThemeId,
    pub scale_pct: u16,
    pub width: u32,
    pub height: u32,
    pub coverage_pct: f64,
    pub regions_audited: usize,
    pub findings_count: usize,
    pub rgba_digest: String,
}

/// Complete D0-deterministic UI artifact audit report.
#[derive(Debug, Clone, PartialEq)]
pub struct AuditUiReport {
    pub schema: u32,
    pub suite: String,
    pub passed: bool,
    pub require_matrix: bool,
    pub matrix_complete: bool,
    pub manifest_digest: String,
    pub frames_audited: usize,
    pub frames: Vec<FrameAuditSummary>,
    pub layouts_audited: usize,
    pub layout_boxes_audited: usize,
    pub layout_digest: String,
    pub cvd_pairs_audited: usize,
    pub min_cvd_delta_e: Option<f64>,
    pub cvd_moonshot_35_met: bool,
    pub a11y_format: A11yInputFormat,
    pub a11y_trees_audited: usize,
    pub a11y_nodes_audited: usize,
    pub a11y_completeness_pct: f64,
    pub a11y_digest: String,
    pub callouts_audited: usize,
    pub callout_overlaps: usize,
    pub callout_crossing_pct: f64,
    pub finding_counts: BTreeMap<String, usize>,
    pub findings: Vec<AuditUiFinding>,
    pub digest: String,
}

struct ParsedManifest {
    suite: String,
    frames: Vec<ParsedFrame>,
    layout_path: Option<String>,
    a11y_path: Option<String>,
    status_pairs_inline: Option<Vec<StatusCvdPair>>,
    status_pairs_path: Option<String>,
    callouts_path: Option<String>,
    max_callout_crossing_pct: f64,
    matrix_complete: bool,
}

struct ParsedRegion {
    kind: ProbeKind,
    probe: TextProbeRegion,
}

struct ParsedFrame {
    id: String,
    theme: ThemeId,
    scale_pct: u16,
    width: u32,
    height: u32,
    expected_rgba_bytes: usize,
    bg_rgb: Rgb8,
    rgba_path: String,
    regions: Vec<ParsedRegion>,
    layout_path: Option<String>,
    a11y_path: Option<String>,
}

/// Audits a UI artifact directory read-only, failing closed on any I/O, schema, path-escape, or
/// anti-gaming violation (`NS-IO`, `NS-CONFIG`, `NS-ANTI-GAME`).
pub fn audit_ui_dir(artifact_dir: &Path, opts: AuditUiOptions) -> Result<AuditUiReport, NorthStarError> {
    audit_ui_dir_inner(artifact_dir, opts).map_err(sanitize_northstar_err)
}

fn audit_ui_dir_inner(artifact_dir: &Path, opts: AuditUiOptions) -> Result<AuditUiReport, NorthStarError> {
    let canonical_root = fs::canonicalize(artifact_dir).map_err(|e| {
        NorthStarError::new("NS-IO", format!("cannot resolve artifact directory '{}': {e}", artifact_dir.display()))
    })?;
    let root_meta = fs::metadata(&canonical_root).map_err(|e| {
        NorthStarError::new("NS-IO", format!("cannot stat artifact directory '{}': {e}", artifact_dir.display()))
    })?;
    if !root_meta.is_dir() {
        return Err(NorthStarError::new(
            "NS-CONFIG",
            format!("artifact path '{}' is not a directory", artifact_dir.display()),
        ));
    }

    let manifest_abs = resolve_artifact_path(&canonical_root, "manifest.json", "manifest")?;
    let manifest_val = read_bounded_json(&manifest_abs, "manifest.json")?;
    let manifest = parse_manifest(&manifest_val, opts)?;
    let manifest_canon = to_canonical_bytes(&canonicalize_manifest(&manifest))
        .map_err(|e| NorthStarError::new("NS-CONFIG", format!("cannot canonicalize manifest.json: {e}")))?;
    let manifest_digest = digest_bytes(&manifest_canon).to_string();

    let mut findings: Vec<AuditUiFinding> = Vec::new();

    // 1. Audit RGBA8 frames & probe regions.
    let mut frame_summaries = Vec::with_capacity(manifest.frames.len());
    for frame in &manifest.frames {
        let frame_err_id = sanitize_err_label(&frame.id);
        let rgba_abs =
            resolve_artifact_path(&canonical_root, &frame.rgba_path, &format!("frame '{frame_err_id}' rgba_path"))?;
        let pixels = read_bounded_file(&rgba_abs, MAX_RGBA_BYTES, &format!("frame '{frame_err_id}' rgba"))?;
        if pixels.len() != frame.expected_rgba_bytes {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!(
                    "frame '{frame_err_id}' RGBA byte length {} != expected {} ({}x{}x4)",
                    pixels.len(),
                    frame.expected_rgba_bytes,
                    frame.width,
                    frame.height
                ),
            ));
        }

        // Anti-gaming guard: reject uniform solid frames (< 2 distinct alpha-composited RGB colors).
        if !has_two_distinct_composited_colors(&pixels, frame.bg_rgb) {
            return Err(NorthStarError::new(
                "NS-ANTI-GAME",
                format!(
                    "frame '{frame_err_id}' has fewer than 2 distinct alpha-composited RGB colors (uniform solid frame)"
                ),
            ));
        }

        // Partition regions: positive-area OOB rects emit NS-VIS-OOB-REGION instead of silent clamping.
        let mut frame_findings_count = 0usize;
        let mut in_bounds_regions = Vec::with_capacity(frame.regions.len());
        let fw = f64::from(frame.width);
        let fh = f64::from(frame.height);
        for parsed_region in &frame.regions {
            let region = &parsed_region.probe;
            let positive_area = region.rect.is_valid() && region.rect.w > 0.0 && region.rect.h > 0.0;
            let oob = positive_area
                && (region.rect.x < -1e-6
                    || region.rect.y < -1e-6
                    || !region.rect.right().is_finite()
                    || region.rect.right() > fw + 1e-6
                    || !region.rect.bottom().is_finite()
                    || region.rect.bottom() > fh + 1e-6);
            if oob {
                frame_findings_count += 1;
                findings.push(AuditUiFinding {
                    category: FindingCategory::Vis,
                    code: "NS-VIS-OOB-REGION",
                    subject: format!("{}:{}", frame.id, region.id),
                    detail: format!(
                        "probe region ({:.1},{:.1},{:.1}x{:.1}) extends outside frame {}x{}",
                        region.rect.x, region.rect.y, region.rect.w, region.rect.h, frame.width, frame.height
                    ),
                });
            } else {
                in_bounds_regions.push(region.clone());
            }
        }

        let img = RgbaImage { width: frame.width, height: frame.height, pixels };
        let (vis_findings, rgba_digest, coverage_pct) = audit_rgba_frame(&img, frame.bg_rgb, &in_bounds_regions)?;
        frame_findings_count += vis_findings.len();
        for f in vis_findings {
            findings.push(AuditUiFinding {
                category: FindingCategory::Vis,
                code: f.code,
                subject: format!("{}:{}", frame.id, f.subject),
                detail: f.detail,
            });
        }

        frame_summaries.push(FrameAuditSummary {
            id: frame.id.clone(),
            theme: frame.theme,
            scale_pct: frame.scale_pct,
            width: frame.width,
            height: frame.height,
            coverage_pct,
            regions_audited: frame.regions.len(),
            findings_count: frame_findings_count,
            rgba_digest,
        });
    }

    // 2. Audit 2D layout trees (top-level and/or per-frame).
    let mut layouts_audited = 0usize;
    let mut layout_boxes_audited = 0usize;
    let mut layout_canon_entries: Vec<CValue> = Vec::new();

    if let Some(rel) = &manifest.layout_path {
        let abs = resolve_artifact_path(&canonical_root, rel, "layout_path")?;
        let val = read_bounded_json(&abs, "layout_path")?;
        let force_kiosk = manifest.frames.iter().all(|f| f.theme == ThemeId::Floor)
            || manifest.frames.iter().any(|f| f.theme == ThemeId::Floor && f.layout_path.is_none());
        let boxes = parse_layout_json(&val, force_kiosk, "layout_path")?;
        layouts_audited += 1;
        layout_boxes_audited += boxes.len();
        for f in audit_layout(&boxes) {
            findings.push(AuditUiFinding {
                category: FindingCategory::Lay,
                code: f.code,
                subject: format!("layout:{}", f.subject),
                detail: f.detail,
            });
        }
        layout_canon_entries.push(canonicalize_layout("layout", &boxes));
    }

    for frame in &manifest.frames {
        if let Some(rel) = &frame.layout_path {
            let field = format!("frame '{}' layout_path", sanitize_err_label(&frame.id));
            let abs = resolve_artifact_path(&canonical_root, rel, &field)?;
            let val = read_bounded_json(&abs, &field)?;
            let force_kiosk = frame.theme == ThemeId::Floor;
            let boxes = parse_layout_json(&val, force_kiosk, &field)?;
            layouts_audited += 1;
            layout_boxes_audited += boxes.len();
            for f in audit_layout(&boxes) {
                findings.push(AuditUiFinding {
                    category: FindingCategory::Lay,
                    code: f.code,
                    subject: format!("{}:{}", frame.id, f.subject),
                    detail: f.detail,
                });
            }
            layout_canon_entries.push(canonicalize_layout(&frame.id, &boxes));
        }
    }

    let layout_canon_bytes = to_canonical_bytes(&CValue::Arr(layout_canon_entries))
        .map_err(|e| NorthStarError::new("NS-IO", format!("cannot canonicalize layout summary: {e}")))?;
    let layout_digest = digest_bytes(&layout_canon_bytes).to_string();

    // 3. Audit optional Machado (2009) CVD status pairs.
    let mut cvd_pairs_audited = 0usize;
    let mut min_cvd_delta_e: Option<f64> = None;
    let status_pairs = match (&manifest.status_pairs_inline, &manifest.status_pairs_path) {
        (Some(inline), None) => Some(inline.clone()),
        (None, Some(rel)) => {
            let abs = resolve_artifact_path(&canonical_root, rel, "status_pairs_path")?;
            let val = read_bounded_json(&abs, "status_pairs_path")?;
            let mut pairs = parse_status_pairs(&val, true)?;
            pairs.sort_by(|a, b| a.id.cmp(&b.id));
            Some(pairs)
        }
        (None, None) => None,
        (Some(_), Some(_)) => {
            return Err(NorthStarError::new(
                "NS-CONFIG",
                "manifest cannot specify both 'status_pairs' and 'status_pairs_path'",
            ));
        }
    };
    if let Some(pairs) = status_pairs {
        cvd_pairs_audited = pairs.len();
        let (min_de, cvd_findings) = audit_status_cvd(&pairs);
        min_cvd_delta_e = min_de;
        for f in cvd_findings {
            findings.push(AuditUiFinding {
                category: FindingCategory::Cvd,
                code: f.code,
                subject: f.subject,
                detail: f.detail,
            });
        }
    }
    let cvd_moonshot_35_met = min_cvd_delta_e.is_some_and(|d| d.is_finite() && d + 1e-6 >= MIN_CVD_DELTA_E_MOONSHOT);

    // 4. Audit AccessKit trees (top-level and/or per-frame).
    let mut a11y_sources: Vec<(String, PathBuf, bool)> = Vec::new();
    if let Some(rel) = &manifest.a11y_path {
        let abs = resolve_artifact_path(&canonical_root, rel, "a11y_path")?;
        a11y_sources.push(("a11y".to_owned(), abs, false));
    }
    for frame in &manifest.frames {
        if let Some(rel) = &frame.a11y_path {
            let field = format!("frame '{}' a11y_path", sanitize_err_label(&frame.id));
            let abs = resolve_artifact_path(&canonical_root, rel, &field)?;
            a11y_sources.push((frame.id.clone(), abs, true));
        }
    }
    if a11y_sources.is_empty() {
        return Err(NorthStarError::new(
            "NS-CONFIG",
            "manifest must provide top-level 'a11y_path' or at least one frame 'a11y_path'",
        ));
    }

    let mut primary_a11y_format: Option<A11yInputFormat> = None;
    let mut a11y_trees_audited = 0usize;
    let mut a11y_nodes_audited = 0usize;
    let mut min_a11y_pct = 100.0_f64;
    let mut a11y_any_findings = false;
    let mut a11y_canon_entries: Vec<CValue> = Vec::new();

    for (label, abs, prefix_subject) in &a11y_sources {
        let err_label = sanitize_err_label(label);
        let val = read_bounded_json(abs, &err_label)?;
        let (fmt, mut nodes) = parse_a11y_json(&val, &err_label)?;
        nodes.sort_by(|a, b| a.id.cmp(&b.id));
        if primary_a11y_format.is_none() {
            primary_a11y_format = Some(fmt);
        }
        a11y_trees_audited += 1;
        a11y_nodes_audited += nodes.len();
        let (pct, tree_findings) = audit_a11y_checked(&nodes);
        if !tree_findings.is_empty() {
            a11y_any_findings = true;
        }
        if pct < min_a11y_pct {
            min_a11y_pct = pct;
        }
        for mut f in tree_findings {
            if *prefix_subject {
                f.subject = format!("{label}:{}", f.subject);
            }
            findings.push(f);
        }
        a11y_canon_entries.push(canonicalize_a11y_tree(label, &nodes));
    }

    let a11y_completeness_pct = if a11y_any_findings { round2(min_a11y_pct).min(99.99) } else { round2(min_a11y_pct) };
    let a11y_format = primary_a11y_format.unwrap_or(A11yInputFormat::Canonical);
    let a11y_canon_bytes = to_canonical_bytes(&CValue::Arr(a11y_canon_entries))
        .map_err(|e| NorthStarError::new("NS-IO", format!("cannot canonicalize a11y summary: {e}")))?;
    let a11y_digest = digest_bytes(&a11y_canon_bytes).to_string();

    // 5. Audit optional 3D callouts.
    let mut callouts_audited = 0usize;
    let mut callout_overlaps = 0usize;
    let mut callout_crossing_pct = 0.0_f64;
    if let Some(rel) = &manifest.callouts_path {
        let abs = resolve_artifact_path(&canonical_root, rel, "callouts_path")?;
        let val = read_bounded_json(&abs, "callouts_path")?;
        let mut callouts = parse_callouts_json(&val)?;
        callouts.sort_by(|a, b| a.id.cmp(&b.id));
        callouts_audited = callouts.len();
        let (overlaps, crossings, crossing_pct) = audit_callouts_3d(&callouts);
        callout_overlaps = overlaps;
        callout_crossing_pct = round2(crossing_pct);
        if overlaps > 0 {
            findings.push(AuditUiFinding {
                category: FindingCategory::Vis,
                code: "NS-VIS-CALLOUT-OVERLAP",
                subject: "callouts".to_owned(),
                detail: format!("{overlaps} overlapping 3D callout box pair(s) across {callouts_audited} callouts"),
            });
        }
        if crossing_pct > manifest.max_callout_crossing_pct + 1e-6 {
            findings.push(AuditUiFinding {
                category: FindingCategory::Vis,
                code: "NS-VIS-CALLOUT-CROSSING",
                subject: "callouts".to_owned(),
                detail: format!(
                    "3D callout leader crossings {:.2}% ({crossings} pair(s)) exceeds max {:.2}%",
                    crossing_pct, manifest.max_callout_crossing_pct
                ),
            });
        }
    }

    // Sort findings deterministically by (code, subject, detail) and tally categories.
    findings.sort_by(|a, b| a.code.cmp(b.code).then(a.subject.cmp(&b.subject)).then(a.detail.cmp(&b.detail)));

    let mut finding_counts = BTreeMap::new();
    for cat in [FindingCategory::A11y, FindingCategory::Cvd, FindingCategory::Lay, FindingCategory::Vis] {
        finding_counts.insert(cat.as_str().to_owned(), 0usize);
    }
    for f in &findings {
        if let Some(c) = finding_counts.get_mut(f.category.as_str()) {
            *c += 1;
        }
    }

    let passed = findings.is_empty();
    let frames_audited = frame_summaries.len();
    let mut report = AuditUiReport {
        schema: AUDIT_UI_SCHEMA,
        suite: manifest.suite,
        passed,
        require_matrix: opts.require_matrix,
        matrix_complete: manifest.matrix_complete,
        manifest_digest,
        frames_audited,
        frames: frame_summaries,
        layouts_audited,
        layout_boxes_audited,
        layout_digest,
        cvd_pairs_audited,
        min_cvd_delta_e,
        cvd_moonshot_35_met,
        a11y_format,
        a11y_trees_audited,
        a11y_nodes_audited,
        a11y_completeness_pct,
        a11y_digest,
        callouts_audited,
        callout_overlaps,
        callout_crossing_pct,
        finding_counts,
        findings,
        digest: String::new(),
    };

    let payload_without_digest = canonical_payload_map(&report);
    let payload_bytes = to_canonical_bytes(&CValue::Obj(payload_without_digest))
        .map_err(|e| NorthStarError::new("NS-IO", format!("canonicalising audit-ui report failed: {e}")))?;
    report.digest = digest_bytes(&payload_bytes).to_string();

    Ok(report)
}

/// Runs [`audit_ui_dir`] and, when `out_dir` is `Some`, writes `audit-ui.json` and `AUDIT-UI.md`.
/// Writes zero files when `out_dir` is `None`.
pub fn audit_ui_and_write(
    artifact_dir: &Path,
    out_dir: Option<&Path>,
    opts: AuditUiOptions,
) -> Result<AuditUiReport, NorthStarError> {
    let report = audit_ui_dir(artifact_dir, opts)?;
    if let Some(out) = out_dir {
        fs::create_dir_all(out).map_err(|e| {
            sanitize_northstar_err(NorthStarError::new("NS-IO", format!("cannot create '{}': {e}", out.display())))
        })?;
        let json_bytes = audit_ui_report_to_canonical_json(&report)?;
        let md = render_audit_ui_markdown(&report);
        fs::write(out.join("audit-ui.json"), &json_bytes).map_err(|e| {
            sanitize_northstar_err(NorthStarError::new("NS-IO", format!("cannot write audit-ui.json: {e}")))
        })?;
        fs::write(out.join("AUDIT-UI.md"), md.as_bytes()).map_err(|e| {
            sanitize_northstar_err(NorthStarError::new("NS-IO", format!("cannot write AUDIT-UI.md: {e}")))
        })?;
    }
    Ok(report)
}

/// Serializes [`AuditUiReport`] to canonical RFC 8785 JSON bytes including its self-verifying
/// top-level `digest`.
pub fn audit_ui_report_to_canonical_json(report: &AuditUiReport) -> Result<Vec<u8>, NorthStarError> {
    let mut map = canonical_payload_map(report);
    map.insert("digest".to_owned(), CValue::Str(report.digest.clone()));
    to_canonical_bytes(&CValue::Obj(map)).map_err(|e| {
        sanitize_northstar_err(NorthStarError::new("NS-IO", format!("canonicalising audit-ui report failed: {e}")))
    })
}

/// Renders a human- and agent-readable Markdown summary (`AUDIT-UI.md`).
pub fn render_audit_ui_markdown(report: &AuditUiReport) -> String {
    let mut md = String::new();
    let verdict = if report.passed { "PASS" } else { "FAIL" };
    md.push_str("# Metrology Maven North Star UI Artifact Audit\n\n");
    md.push_str("_Generated by `fid-northstar audit-ui` (`PLAT.HW.SUITE.NSTAR`, D-056). Do not hand-edit._\n\n");
    md.push_str(&format!(
        "- **Suite:** `{}`\n- **Verdict:** **{}**\n- **Matrix required / complete:** {} / {}\n- **Frames audited:** {}\n- **Layouts / boxes audited:** {} / {}\n- **CVD pairs / min ΔE / moonshot ≥35:** {} / {} / {}\n- **AccessKit format / trees / nodes / completeness:** `{}` / {} / {} / {:.2}%\n- **3D callouts / overlaps / crossing %:** {} / {} / {:.2}%\n- **Total findings:** {} (vis={}, lay={}, cvd={}, a11y={})\n- **Canonical digest:** `{}`\n\n",
        escape_md_inline_code(&report.suite),
        verdict,
        report.require_matrix,
        report.matrix_complete,
        report.frames_audited,
        report.layouts_audited,
        report.layout_boxes_audited,
        report.cvd_pairs_audited,
        report.min_cvd_delta_e.map_or_else(|| "n/a".to_owned(), |d| format!("{d:.2} dE")),
        report.cvd_moonshot_35_met,
        report.a11y_format.as_str(),
        report.a11y_trees_audited,
        report.a11y_nodes_audited,
        report.a11y_completeness_pct,
        report.callouts_audited,
        report.callout_overlaps,
        report.callout_crossing_pct,
        report.findings.len(),
        report.finding_counts.get("vis").copied().unwrap_or(0),
        report.finding_counts.get("lay").copied().unwrap_or(0),
        report.finding_counts.get("cvd").copied().unwrap_or(0),
        report.finding_counts.get("a11y").copied().unwrap_or(0),
        report.digest
    ));

    md.push_str("## Audited Frames\n\n");
    md.push_str("| Frame ID | Theme | Scale | Size | Coverage % | Regions | Findings | RGBA Digest |\n");
    md.push_str("|---|---|---:|---|---:|---:|---:|---|\n");
    for f in &report.frames {
        md.push_str(&format!(
            "| `{}` | `{}` | {}% | {}x{} | {:.2}% | {} | {} | `{}` |\n",
            escape_md_table_cell(&f.id),
            f.theme.as_str(),
            f.scale_pct,
            f.width,
            f.height,
            f.coverage_pct,
            f.regions_audited,
            f.findings_count,
            f.rgba_digest
        ));
    }
    md.push('\n');

    md.push_str("## Findings\n\n");
    if report.findings.is_empty() {
        md.push_str("Zero findings.\n");
    } else {
        md.push_str("| Category | Code | Subject | Detail |\n");
        md.push_str("|---|---|---|---|\n");
        for f in &report.findings {
            md.push_str(&format!(
                "| `{}` | `{}` | `{}` | {} |\n",
                f.category.as_str(),
                f.code,
                escape_md_table_cell(&f.subject),
                escape_md_table_cell(&f.detail)
            ));
        }
    }
    md
}

fn escape_md_inline_code(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\r' | '\n' => out.push(' '),
            '`' => out.push('\''),
            other => out.push(other),
        }
    }
    out
}

fn escape_md_table_cell(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\r' | '\n' => out.push(' '),
            '`' => out.push('\''),
            '\\' => out.push_str("\\\\"),
            '|' => out.push_str("\\|"),
            other => out.push(other),
        }
    }
    out
}

// ------------------------------------------------------------------ path containment & bounded I/O

fn sanitize_err_label(s: &str) -> String {
    s.chars().map(|ch| if ch.is_control() || (ch as u32) < 0x20 || ch == '\x7f' { '?' } else { ch }).collect()
}

fn sanitize_northstar_err(mut err: NorthStarError) -> NorthStarError {
    err.message = sanitize_err_label(&err.message);
    err
}

fn resolve_artifact_path(canonical_root: &Path, rel: &str, field: &str) -> Result<PathBuf, NorthStarError> {
    let field = sanitize_err_label(field);
    if rel.is_empty() || rel.trim() != rel || rel.trim().is_empty() {
        return Err(NorthStarError::new("NS-CONFIG", format!("{field} must be a non-empty trimmed relative path")));
    }
    if rel.bytes().any(|b| b < 0x20 || b == 0x7f) || rel.chars().any(char::is_control) {
        return Err(NorthStarError::new("NS-CONFIG", format!("{field} contains disallowed control character")));
    }
    if rel.contains('\\') || rel.starts_with('/') || rel.ends_with('/') {
        return Err(NorthStarError::new("NS-CONFIG", format!("{field} '{rel}' contains disallowed path syntax")));
    }
    if rel.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..") {
        return Err(NorthStarError::new("NS-CONFIG", format!("{field} '{rel}' contains disallowed path segment")));
    }
    // Cross-platform rejection of Windows drive-letter prefixes (e.g. "C:foo").
    let bytes = rel.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(NorthStarError::new("NS-CONFIG", format!("{field} '{rel}' contains drive prefix")));
    }
    let rel_path = Path::new(rel);
    if rel_path.is_absolute() {
        return Err(NorthStarError::new("NS-CONFIG", format!("{field} '{rel}' must be relative")));
    }
    let mut comp_count = 0usize;
    for comp in rel_path.components() {
        match comp {
            Component::Normal(_) => comp_count += 1,
            _ => {
                return Err(NorthStarError::new(
                    "NS-CONFIG",
                    format!("{field} '{rel}' contains disallowed path component"),
                ));
            }
        }
    }
    if comp_count == 0 {
        return Err(NorthStarError::new("NS-CONFIG", format!("{field} '{rel}' has no path components")));
    }

    let candidate = canonical_root.join(rel_path);
    let resolved = fs::canonicalize(&candidate)
        .map_err(|e| NorthStarError::new("NS-IO", format!("cannot resolve {field} '{rel}': {e}")))?;
    if !resolved.starts_with(canonical_root) || resolved == canonical_root {
        return Err(NorthStarError::new("NS-CONFIG", format!("{field} '{rel}' escapes artifact directory")));
    }
    Ok(resolved)
}

fn read_bounded_file(path: &Path, max_bytes: usize, label: &str) -> Result<Vec<u8>, NorthStarError> {
    let label = sanitize_err_label(label);
    // Reject non-regular files (such as Unix FIFOs) and oversized files BEFORE File::open(path)
    // so opening a named pipe cannot block the auditor indefinitely in open(2).
    let pre_meta = fs::metadata(path).map_err(|e| NorthStarError::new("NS-IO", format!("cannot stat {label}: {e}")))?;
    if !pre_meta.is_file() {
        return Err(NorthStarError::new("NS-CONFIG", format!("{label} is not a regular file")));
    }
    if pre_meta.len() > max_bytes as u64 {
        return Err(NorthStarError::new("NS-CONFIG", format!("{label} exceeds {max_bytes} bytes")));
    }
    let file = File::open(path).map_err(|e| NorthStarError::new("NS-IO", format!("cannot open {label}: {e}")))?;
    let meta = file.metadata().map_err(|e| NorthStarError::new("NS-IO", format!("cannot stat {label}: {e}")))?;
    if !meta.is_file() {
        return Err(NorthStarError::new("NS-CONFIG", format!("{label} is not a regular file")));
    }
    if meta.len() > max_bytes as u64 {
        return Err(NorthStarError::new("NS-CONFIG", format!("{label} exceeds {max_bytes} bytes")));
    }
    let cap = usize::try_from(meta.len())
        .map_err(|_| NorthStarError::new("NS-CONFIG", format!("{label} size overflows usize")))?;
    let mut buf = Vec::with_capacity(cap);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| NorthStarError::new("NS-IO", format!("cannot read {label}: {e}")))?;
    if buf.len() > max_bytes {
        return Err(NorthStarError::new("NS-CONFIG", format!("{label} exceeds {max_bytes} bytes")));
    }
    Ok(buf)
}

fn read_bounded_json(path: &Path, label: &str) -> Result<CValue, NorthStarError> {
    let label = sanitize_err_label(label);
    let bytes = read_bounded_file(path, MAX_AUDIT_JSON_BYTES, &label)?;
    parse_with_budget(&bytes, MAX_AUDIT_JSON_BYTES, MAX_AUDIT_JSON_DEPTH, MAX_AUDIT_JSON_ELEMENTS)
        .map_err(|e| NorthStarError::new("NS-CONFIG", format!("invalid {label} JSON: {e}")))
}

fn has_two_distinct_composited_colors(pixels: &[u8], bg_expected: Rgb8) -> bool {
    let mut first: Option<Rgb8> = None;
    for chunk in pixels.chunks_exact(4) {
        let comp = composite_rgba_over(chunk[0], chunk[1], chunk[2], chunk[3], bg_expected);
        match first {
            None => first = Some(comp),
            Some(prev) if prev != comp => return true,
            Some(_) => {}
        }
    }
    false
}

// ------------------------------------------------------------------ manifest parsing

fn parse_manifest(root: &CValue, opts: AuditUiOptions) -> Result<ParsedManifest, NorthStarError> {
    let obj = expect_obj(root, "manifest.json root")?;
    check_allowed_keys(
        obj,
        &[
            "schema",
            "suite",
            "frames",
            "layout_path",
            "a11y_path",
            "status_pairs",
            "status_pairs_path",
            "callouts_path",
            "max_callout_crossing_pct",
        ],
        "manifest.json",
    )?;

    let schema = req_exact_u32(obj, "schema", "manifest.json")?;
    if schema != AUDIT_UI_SCHEMA {
        return Err(NorthStarError::new(
            "NS-CONFIG",
            format!("manifest.json schema must be {AUDIT_UI_SCHEMA}, got {schema}"),
        ));
    }
    let suite = req_non_empty_str(obj, "suite", "manifest.json")?;
    let layout_path = opt_non_empty_str(obj, "layout_path", "manifest.json")?;
    let a11y_path = opt_non_empty_str(obj, "a11y_path", "manifest.json")?;
    let status_pairs_path = opt_non_empty_str(obj, "status_pairs_path", "manifest.json")?;
    let has_status_pairs_inline = obj.get("status_pairs").is_some_and(|v| !matches!(v, CValue::Null));
    if has_status_pairs_inline && status_pairs_path.is_some() {
        return Err(NorthStarError::new(
            "NS-CONFIG",
            "manifest.json cannot specify both 'status_pairs' and 'status_pairs_path'",
        ));
    }
    let status_pairs_inline = match obj.get("status_pairs") {
        None | Some(CValue::Null) => None,
        Some(v) => {
            let mut pairs = parse_status_pairs(v, false)?;
            pairs.sort_by(|a, b| a.id.cmp(&b.id));
            Some(pairs)
        }
    };
    let callouts_path = opt_non_empty_str(obj, "callouts_path", "manifest.json")?;

    let max_callout_crossing_pct = match obj.get("max_callout_crossing_pct") {
        None | Some(CValue::Null) => 0.0,
        Some(v) => {
            let n = expect_finite_f64(v, "manifest.json 'max_callout_crossing_pct'")?;
            if n < 0.0 {
                return Err(NorthStarError::new(
                    "NS-CONFIG",
                    format!("manifest.json 'max_callout_crossing_pct' must be >= 0.0, got {n}"),
                ));
            }
            if n > MAX_CALLOUT_CROSSING_FLOOR_PCT + 1e-9 {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "manifest.json 'max_callout_crossing_pct' ({n}) exceeds floor {MAX_CALLOUT_CROSSING_FLOOR_PCT}"
                    ),
                ));
            }
            n
        }
    };

    let frames_arr = match obj.get("frames") {
        Some(CValue::Arr(arr)) => arr,
        _ => return Err(NorthStarError::new("NS-CONFIG", "manifest.json missing 'frames' array")),
    };
    if frames_arr.is_empty() {
        return Err(NorthStarError::new("NS-ANTI-GAME", "manifest.json declares zero frames"));
    }
    if frames_arr.len() > MAX_FRAMES_PER_MANIFEST {
        return Err(NorthStarError::new(
            "NS-CONFIG",
            format!("manifest.json declares {} frames, exceeding max {MAX_FRAMES_PER_MANIFEST}", frames_arr.len()),
        ));
    }

    let mut frames = Vec::with_capacity(frames_arr.len());
    let mut seen_ids = BTreeSet::new();
    let mut seen_cells = BTreeSet::new();
    for (idx, item) in frames_arr.iter().enumerate() {
        let frame = parse_frame(item, idx)?;
        if !seen_ids.insert(frame.id.clone()) {
            return Err(NorthStarError::new(
                "NS-CONFIG",
                format!("duplicate frame id '{}'", sanitize_err_label(&frame.id)),
            ));
        }
        if !seen_cells.insert((frame.theme, frame.scale_pct)) {
            return Err(NorthStarError::new(
                "NS-CONFIG",
                format!("duplicate canonical (theme, scale) cell ({}, {}%)", frame.theme.as_str(), frame.scale_pct),
            ));
        }
        frames.push(frame);
    }

    let mut missing_cells = Vec::new();
    for theme in ThemeId::ALL {
        for scale in REQUIRED_MATRIX_SCALES {
            if !seen_cells.contains(&(theme, scale)) {
                missing_cells.push(format!("({}, {}%)", theme.as_str(), scale));
            }
        }
    }
    let matrix_complete = missing_cells.is_empty();

    if opts.require_matrix && !matrix_complete {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!(
                "incomplete 4x4 theme x scale matrix; missing {} cell(s): {}",
                missing_cells.len(),
                missing_cells.join(", ")
            ),
        ));
    }

    let any_frame_layout = frames.iter().any(|f| f.layout_path.is_some());
    let all_frames_layout = frames.iter().all(|f| f.layout_path.is_some());
    if layout_path.is_none() && !any_frame_layout {
        return Err(NorthStarError::new(
            "NS-CONFIG",
            "manifest.json must provide top-level 'layout_path' or at least one frame 'layout_path'",
        ));
    }
    if opts.require_matrix && layout_path.is_none() && !all_frames_layout {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            "under --require-matrix, manifest.json must provide top-level 'layout_path' or every frame must supply 'layout_path'",
        ));
    }

    let any_frame_a11y = frames.iter().any(|f| f.a11y_path.is_some());
    if a11y_path.is_none() && !any_frame_a11y {
        return Err(NorthStarError::new(
            "NS-CONFIG",
            "manifest.json must provide top-level 'a11y_path' or at least one frame 'a11y_path'",
        ));
    }

    frames.sort_by(|a, b| a.theme.cmp(&b.theme).then(a.scale_pct.cmp(&b.scale_pct)).then(a.id.cmp(&b.id)));

    Ok(ParsedManifest {
        suite,
        frames,
        layout_path,
        a11y_path,
        status_pairs_inline,
        status_pairs_path,
        callouts_path,
        max_callout_crossing_pct,
        matrix_complete,
    })
}

fn rgb_to_hex(c: Rgb8) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
}

fn opt_str_cvalue(opt: &Option<String>) -> CValue {
    match opt {
        Some(s) => CValue::Str(s.clone()),
        None => CValue::Null,
    }
}

fn canonicalize_manifest(manifest: &ParsedManifest) -> CValue {
    let mut frames_arr = Vec::with_capacity(manifest.frames.len());
    for frame in &manifest.frames {
        let mut regions_arr = Vec::with_capacity(frame.regions.len());
        for r in &frame.regions {
            let mut ro = BTreeMap::new();
            ro.insert("id".to_owned(), CValue::Str(r.probe.id.clone()));
            ro.insert("kind".to_owned(), CValue::Str(r.kind.as_str().to_owned()));
            ro.insert("min_apca_lc".to_owned(), CValue::Num(r.probe.min_apca_lc));
            ro.insert("min_wcag".to_owned(), CValue::Num(r.probe.min_wcag));
            ro.insert("rect".to_owned(), rect_to_cvalue(r.probe.rect));
            regions_arr.push(CValue::Obj(ro));
        }
        let mut fo = BTreeMap::new();
        fo.insert("a11y_path".to_owned(), opt_str_cvalue(&frame.a11y_path));
        fo.insert("bg_hex".to_owned(), CValue::Str(rgb_to_hex(frame.bg_rgb)));
        fo.insert("height".to_owned(), CValue::Num(f64::from(frame.height)));
        fo.insert("id".to_owned(), CValue::Str(frame.id.clone()));
        fo.insert("layout_path".to_owned(), opt_str_cvalue(&frame.layout_path));
        fo.insert("regions".to_owned(), CValue::Arr(regions_arr));
        fo.insert("rgba_path".to_owned(), CValue::Str(frame.rgba_path.clone()));
        fo.insert("scale_pct".to_owned(), CValue::Num(f64::from(frame.scale_pct)));
        fo.insert("theme".to_owned(), CValue::Str(frame.theme.as_str().to_owned()));
        fo.insert("width".to_owned(), CValue::Num(f64::from(frame.width)));
        frames_arr.push(CValue::Obj(fo));
    }

    let status_pairs_val = match &manifest.status_pairs_inline {
        None => CValue::Null,
        Some(pairs) => {
            let mut arr = Vec::with_capacity(pairs.len());
            for p in pairs {
                let mut po = BTreeMap::new();
                po.insert("a_glyph".to_owned(), CValue::Str(p.a_glyph.clone()));
                po.insert("a_hex".to_owned(), CValue::Str(rgb_to_hex(p.a_color)));
                po.insert("a_label".to_owned(), CValue::Str(p.a_label.clone()));
                po.insert("a_text".to_owned(), CValue::Str(p.a_text.clone()));
                po.insert("b_glyph".to_owned(), CValue::Str(p.b_glyph.clone()));
                po.insert("b_hex".to_owned(), CValue::Str(rgb_to_hex(p.b_color)));
                po.insert("b_label".to_owned(), CValue::Str(p.b_label.clone()));
                po.insert("b_text".to_owned(), CValue::Str(p.b_text.clone()));
                po.insert("id".to_owned(), CValue::Str(p.id.clone()));
                po.insert("min_delta_e".to_owned(), CValue::Num(p.min_delta_e));
                po.insert("theme".to_owned(), CValue::Str(p.theme.clone()));
                arr.push(CValue::Obj(po));
            }
            CValue::Arr(arr)
        }
    };

    let mut root = BTreeMap::new();
    root.insert("a11y_path".to_owned(), opt_str_cvalue(&manifest.a11y_path));
    root.insert("callouts_path".to_owned(), opt_str_cvalue(&manifest.callouts_path));
    root.insert("frames".to_owned(), CValue::Arr(frames_arr));
    root.insert("layout_path".to_owned(), opt_str_cvalue(&manifest.layout_path));
    root.insert("max_callout_crossing_pct".to_owned(), CValue::Num(manifest.max_callout_crossing_pct));
    root.insert("schema".to_owned(), CValue::Num(f64::from(AUDIT_UI_SCHEMA)));
    root.insert("status_pairs".to_owned(), status_pairs_val);
    root.insert("status_pairs_path".to_owned(), opt_str_cvalue(&manifest.status_pairs_path));
    root.insert("suite".to_owned(), CValue::Str(manifest.suite.clone()));
    CValue::Obj(root)
}

fn parse_frame(val: &CValue, idx: usize) -> Result<ParsedFrame, NorthStarError> {
    let ctx = format!("frames[{idx}]");
    let obj = expect_obj(val, &ctx)?;
    check_allowed_keys(
        obj,
        &[
            "id",
            "theme",
            "scale",
            "scale_pct",
            "width",
            "height",
            "bg_hex",
            "rgba_path",
            "regions",
            "layout_path",
            "a11y_path",
        ],
        &ctx,
    )?;

    let id = req_non_empty_str(obj, "id", &ctx)?;
    let id_err = sanitize_err_label(&id);
    let theme_str = req_non_empty_str(obj, "theme", &ctx)?;
    let theme = ThemeId::parse(&theme_str)?;
    let scale_pct = parse_frame_scale(obj, &ctx)?;

    let width = req_exact_u32(obj, "width", &ctx)?;
    let height = req_exact_u32(obj, "height", &ctx)?;
    if width == 0 || height == 0 {
        return Err(NorthStarError::new("NS-ANTI-GAME", format!("{ctx} ('{id_err}') has zero width or height")));
    }
    let expected_rgba_bytes =
        (width as usize).checked_mul(height as usize).and_then(|px| px.checked_mul(4)).ok_or_else(|| {
            NorthStarError::new("NS-CONFIG", format!("{ctx} ('{id_err}') RGBA byte size overflows usize"))
        })?;
    if expected_rgba_bytes > MAX_RGBA_BYTES {
        return Err(NorthStarError::new(
            "NS-CONFIG",
            format!("{ctx} ('{id_err}') declared RGBA size {expected_rgba_bytes} exceeds max {MAX_RGBA_BYTES}"),
        ));
    }

    let bg_hex = req_non_empty_str(obj, "bg_hex", &ctx)?;
    let bg_rgb = parse_opaque_hex_rgb(&bg_hex, &format!("{ctx} ('{id_err}') bg_hex"))?;
    let rgba_path = req_non_empty_str(obj, "rgba_path", &ctx)?;
    let layout_path = opt_non_empty_str(obj, "layout_path", &ctx)?;
    let a11y_path = opt_non_empty_str(obj, "a11y_path", &ctx)?;

    let regions_arr = match obj.get("regions") {
        Some(CValue::Arr(arr)) => arr,
        _ => return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} ('{id_err}') missing 'regions' array"))),
    };
    if regions_arr.is_empty() {
        return Err(NorthStarError::new("NS-ANTI-GAME", format!("{ctx} ('{id_err}') declares zero probe regions")));
    }

    let mut regions = Vec::with_capacity(regions_arr.len());
    let mut seen_region_ids = BTreeSet::new();
    for (ridx, rval) in regions_arr.iter().enumerate() {
        let region = parse_probe_region(rval, theme, &id_err, ridx)?;
        if !seen_region_ids.insert(region.probe.id.clone()) {
            return Err(NorthStarError::new(
                "NS-CONFIG",
                format!("frame '{id_err}' has duplicate region id '{}'", sanitize_err_label(&region.probe.id)),
            ));
        }
        regions.push(region);
    }
    regions.sort_by(|a, b| a.probe.id.cmp(&b.probe.id));

    Ok(ParsedFrame {
        id,
        theme,
        scale_pct,
        width,
        height,
        expected_rgba_bytes,
        bg_rgb,
        rgba_path,
        regions,
        layout_path,
        a11y_path,
    })
}

fn parse_frame_scale(obj: &BTreeMap<String, CValue>, ctx: &str) -> Result<u16, NorthStarError> {
    let has_scale = obj.get("scale").is_some_and(|v| !matches!(v, CValue::Null));
    let has_scale_pct = obj.get("scale_pct").is_some_and(|v| !matches!(v, CValue::Null));
    match (has_scale, has_scale_pct) {
        (true, true) => {
            Err(NorthStarError::new("NS-CONFIG", format!("{ctx} cannot specify both 'scale' and 'scale_pct'")))
        }
        (false, false) => Err(NorthStarError::new("NS-CONFIG", format!("{ctx} missing 'scale' or 'scale_pct'"))),
        (true, false) => match obj.get("scale") {
            Some(CValue::Num(n)) => {
                if !n.is_finite() {
                    return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} 'scale' is non-finite")));
                }
                for pct in ALLOWED_SCALES {
                    let expected = f64::from(pct) / 100.0;
                    if (*n - expected).abs() <= 1e-6 {
                        return Ok(pct);
                    }
                }
                Err(NorthStarError::new(
                    "NS-CONFIG",
                    format!("{ctx} invalid scale {n}; expected one of 0.75, 1.0, 1.25, 1.5, 1.75, 2.0"),
                ))
            }
            Some(CValue::Str(s)) => {
                let digits = s.strip_suffix('%').ok_or_else(|| {
                    NorthStarError::new("NS-CONFIG", format!("{ctx} string scale '{s}' must end with '%'"))
                })?;
                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} invalid scale '{s}'")));
                }
                let pct: u16 = digits
                    .parse()
                    .map_err(|_| NorthStarError::new("NS-CONFIG", format!("{ctx} invalid scale '{s}'")))?;
                if ALLOWED_SCALES.contains(&pct) {
                    Ok(pct)
                } else {
                    Err(NorthStarError::new(
                        "NS-CONFIG",
                        format!("{ctx} unsupported scale '{s}'; expected 75%..200% in 25% steps"),
                    ))
                }
            }
            _ => Err(NorthStarError::new("NS-CONFIG", format!("{ctx} 'scale' must be a number or percentage string"))),
        },
        (false, true) => {
            let pct_u32 = req_exact_u32(obj, "scale_pct", ctx)?;
            let pct = u16::try_from(pct_u32)
                .map_err(|_| NorthStarError::new("NS-CONFIG", format!("{ctx} invalid scale_pct {pct_u32}")))?;
            if ALLOWED_SCALES.contains(&pct) {
                Ok(pct)
            } else {
                Err(NorthStarError::new(
                    "NS-CONFIG",
                    format!("{ctx} unsupported scale_pct {pct}; expected one of 75, 100, 125, 150, 175, 200"),
                ))
            }
        }
    }
}

fn parse_probe_region(
    val: &CValue,
    theme: ThemeId,
    frame_id: &str,
    idx: usize,
) -> Result<ParsedRegion, NorthStarError> {
    let ctx = format!("frame '{}' regions[{idx}]", sanitize_err_label(frame_id));
    let obj = expect_obj(val, &ctx)?;
    check_allowed_keys(obj, &["id", "tag", "kind", "rect", "x", "y", "w", "h", "min_wcag", "min_apca_lc"], &ctx)?;

    let id = req_non_empty_str(obj, "id", &ctx)?;
    let id_err = sanitize_err_label(&id);
    let tag_opt = opt_non_empty_str(obj, "tag", &ctx)?;
    let kind_opt = opt_non_empty_str(obj, "kind", &ctx)?;
    let kind = match (tag_opt, kind_opt) {
        (Some(_), Some(_)) => {
            return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} cannot specify both 'tag' and 'kind'")));
        }
        (Some(s), None) | (None, Some(s)) => ProbeKind::parse(&s)?,
        (None, None) => ProbeKind::Text,
    };

    let has_rect = obj.get("rect").is_some_and(|v| !matches!(v, CValue::Null));
    let has_flat = ["x", "y", "w", "h"].iter().any(|k| obj.get(*k).is_some_and(|v| !matches!(v, CValue::Null)));
    let rect = match (has_rect, has_flat) {
        (true, true) => {
            return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} cannot mix nested 'rect' and flat x/y/w/h")));
        }
        (false, false) => {
            return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} missing 'rect' or x/y/w/h coordinates")));
        }
        (true, false) => match obj.get("rect") {
            Some(rv) => parse_rect2d(rv, &format!("{ctx}.rect"))?,
            None => return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} missing 'rect'"))),
        },
        (false, true) => Rect2d::new(
            req_finite_f64(obj, "x", &ctx)?,
            req_finite_f64(obj, "y", &ctx)?,
            req_finite_f64(obj, "w", &ctx)?,
            req_finite_f64(obj, "h", &ctx)?,
        ),
    };

    let mandatory_wcag = kind.mandatory_wcag_floor(theme);
    let min_wcag = match obj.get("min_wcag") {
        None | Some(CValue::Null) => kind.default_wcag(theme),
        Some(v) => {
            let n = expect_finite_f64(v, &format!("{ctx} 'min_wcag'"))?;
            if n < 0.0 || n + 1e-9 < mandatory_wcag {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "{ctx} ('{id_err}') min_wcag={n} weakens mandatory floor {mandatory_wcag} for theme '{}'",
                        theme.as_str()
                    ),
                ));
            }
            n
        }
    };

    let mandatory_apca = kind.mandatory_apca_floor(theme);
    let min_apca_lc = match obj.get("min_apca_lc") {
        None | Some(CValue::Null) => kind.default_apca(theme),
        Some(v) => {
            let n = expect_finite_f64(v, &format!("{ctx} 'min_apca_lc'"))?;
            if n < 0.0 || n + 1e-9 < mandatory_apca {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!(
                        "{ctx} ('{id_err}') min_apca_lc={n} weakens mandatory floor {mandatory_apca} for theme '{}'",
                        theme.as_str()
                    ),
                ));
            }
            n
        }
    };

    Ok(ParsedRegion { kind, probe: TextProbeRegion { id, rect, min_wcag, min_apca_lc } })
}

// ------------------------------------------------------------------ 2D layout parsing & validation

fn parse_layout_json(val: &CValue, force_kiosk: bool, ctx: &str) -> Result<Vec<LayoutBox>, NorthStarError> {
    let arr = match val {
        CValue::Arr(a) => a,
        CValue::Obj(obj) => {
            check_allowed_keys(obj, &["schema", "boxes"], ctx)?;
            if let Some(sv) = obj.get("schema") {
                if !matches!(sv, CValue::Null) {
                    let s = expect_exact_u32(sv, &format!("{ctx} 'schema'"))?;
                    if s != AUDIT_UI_SCHEMA {
                        return Err(NorthStarError::new(
                            "NS-CONFIG",
                            format!("{ctx} schema must be {AUDIT_UI_SCHEMA}, got {s}"),
                        ));
                    }
                }
            }
            match obj.get("boxes") {
                Some(CValue::Arr(a)) => a,
                _ => return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} missing 'boxes' array"))),
            }
        }
        _ => return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} must be a JSON array or object"))),
    };

    if arr.is_empty() {
        return Err(NorthStarError::new("NS-ANTI-GAME", format!("{ctx} declares zero layout boxes")));
    }

    let mut boxes = Vec::with_capacity(arr.len());
    let mut ids = BTreeSet::new();
    for (idx, item) in arr.iter().enumerate() {
        let bctx = format!("{ctx}[{idx}]");
        let obj = expect_obj(item, &bctx)?;
        check_allowed_keys(
            obj,
            &["id", "parent_id", "rect", "text_bounds", "interactive", "kiosk_mode", "decimal_column"],
            &bctx,
        )?;
        let id = req_non_empty_str(obj, "id", &bctx)?;
        if !ids.insert(id.clone()) {
            return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} duplicate layout box id '{id}'")));
        }
        let parent_id = opt_non_empty_str(obj, "parent_id", &bctx)?;
        if parent_id.as_deref() == Some(id.as_str()) {
            return Err(NorthStarError::new(
                "NS-CONFIG",
                format!("{ctx} layout box '{id}' references itself as parent"),
            ));
        }
        let rect_val = obj
            .get("rect")
            .ok_or_else(|| NorthStarError::new("NS-CONFIG", format!("{bctx} ('{id}') missing 'rect'")))?;
        let rect = parse_bounded_rect2d(rect_val, &format!("{bctx}.rect"))?;
        let text_bounds = match obj.get("text_bounds") {
            None | Some(CValue::Null) => None,
            Some(v) => Some(parse_bounded_rect2d(v, &format!("{bctx}.text_bounds"))?),
        };
        let interactive = opt_bool(obj, "interactive", &bctx)?.unwrap_or(false);
        let parsed_kiosk = opt_bool(obj, "kiosk_mode", &bctx)?.unwrap_or(false);
        let decimal_column = match obj.get("decimal_column") {
            None | Some(CValue::Null) => None,
            Some(v) => Some(parse_decimal_column(v, &format!("{bctx}.decimal_column"))?),
        };

        boxes.push(LayoutBox {
            id,
            parent_id,
            rect,
            text_bounds,
            interactive,
            kiosk_mode: parsed_kiosk || force_kiosk,
            decimal_column,
        });
    }

    // Reject dangling parent_id and parent-child cycles.
    let mut parent_of = BTreeMap::new();
    for b in &boxes {
        if let Some(pid) = &b.parent_id {
            if !ids.contains(pid) {
                return Err(NorthStarError::new(
                    "NS-CONFIG",
                    format!("{ctx} layout box '{}' references missing parent_id '{pid}'", b.id),
                ));
            }
            parent_of.insert(b.id.as_str(), pid.as_str());
        }
    }
    check_acyclic_parents(&ids, &parent_of, &format!("{ctx} layout"))?;
    boxes.sort_by(|a, b| a.id.cmp(&b.id));

    Ok(boxes)
}

fn parse_decimal_column(val: &CValue, ctx: &str) -> Result<(String, f64), NorthStarError> {
    match val {
        CValue::Obj(obj) => {
            check_allowed_keys(obj, &["column", "x"], ctx)?;
            let col = req_non_empty_str(obj, "column", ctx)?;
            let x = req_bounded_coord(obj, "x", ctx)?;
            Ok((col, x))
        }
        CValue::Arr(arr) => {
            if arr.len() != 2 {
                return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} array must have 2 elements [column, x]")));
            }
            let col = match arr.first() {
                Some(CValue::Str(s)) if !s.trim().is_empty() => s.clone(),
                _ => return Err(NorthStarError::new("NS-CONFIG", format!("{ctx}[0] must be a non-empty column name"))),
            };
            let x = match arr.get(1) {
                Some(v) => expect_bounded_coord(v, &format!("{ctx}[1]"))?,
                None => return Err(NorthStarError::new("NS-CONFIG", format!("{ctx}[1] missing"))),
            };
            Ok((col, x))
        }
        _ => Err(NorthStarError::new("NS-CONFIG", format!("{ctx} must be {{column, x}} or [column, x]"))),
    }
}

fn canonicalize_layout(label: &str, boxes: &[LayoutBox]) -> CValue {
    let mut sorted: Vec<&LayoutBox> = boxes.iter().collect();
    sorted.sort_by(|a, b| a.id.cmp(&b.id));
    let mut arr = Vec::with_capacity(sorted.len());
    for b in sorted {
        let mut o = BTreeMap::new();
        o.insert("id".to_owned(), CValue::Str(b.id.clone()));
        o.insert("interactive".to_owned(), CValue::Bool(b.interactive));
        o.insert("kiosk_mode".to_owned(), CValue::Bool(b.kiosk_mode));
        o.insert(
            "parent_id".to_owned(),
            match &b.parent_id {
                Some(p) => CValue::Str(p.clone()),
                None => CValue::Null,
            },
        );
        o.insert("rect".to_owned(), rect_to_cvalue(b.rect));
        o.insert(
            "text_bounds".to_owned(),
            match b.text_bounds {
                Some(tb) => rect_to_cvalue(tb),
                None => CValue::Null,
            },
        );
        o.insert(
            "decimal_column".to_owned(),
            match &b.decimal_column {
                Some((c, x)) => {
                    let mut dc = BTreeMap::new();
                    dc.insert("column".to_owned(), CValue::Str(c.clone()));
                    dc.insert("x".to_owned(), CValue::Num(*x));
                    CValue::Obj(dc)
                }
                None => CValue::Null,
            },
        );
        arr.push(CValue::Obj(o));
    }
    let mut entry = BTreeMap::new();
    entry.insert("boxes".to_owned(), CValue::Arr(arr));
    entry.insert("label".to_owned(), CValue::Str(label.to_owned()));
    CValue::Obj(entry)
}

fn rect_to_cvalue(r: Rect2d) -> CValue {
    let mut o = BTreeMap::new();
    o.insert("h".to_owned(), CValue::Num(r.h));
    o.insert("w".to_owned(), CValue::Num(r.w));
    o.insert("x".to_owned(), CValue::Num(r.x));
    o.insert("y".to_owned(), CValue::Num(r.y));
    CValue::Obj(o)
}

// ------------------------------------------------------------------ CVD status pairs parsing

fn parse_status_pairs(val: &CValue, from_file: bool) -> Result<Vec<StatusCvdPair>, NorthStarError> {
    let ctx = if from_file { "status_pairs_path" } else { "status_pairs" };
    let arr = match val {
        CValue::Arr(a) => a,
        CValue::Obj(obj) if from_file => {
            check_allowed_keys(obj, &["schema", "status_pairs"], ctx)?;
            if let Some(sv) = obj.get("schema") {
                if !matches!(sv, CValue::Null) {
                    let s = expect_exact_u32(sv, &format!("{ctx} 'schema'"))?;
                    if s != AUDIT_UI_SCHEMA {
                        return Err(NorthStarError::new(
                            "NS-CONFIG",
                            format!("{ctx} schema must be {AUDIT_UI_SCHEMA}, got {s}"),
                        ));
                    }
                }
            }
            match obj.get("status_pairs") {
                Some(CValue::Arr(a)) => a,
                _ => return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} missing 'status_pairs' array"))),
            }
        }
        _ => return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} must be a JSON array"))),
    };

    if arr.is_empty() {
        return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} must not be empty when present")));
    }

    let mut pairs = Vec::with_capacity(arr.len());
    let mut seen_ids = BTreeSet::new();
    for (idx, item) in arr.iter().enumerate() {
        let pctx = format!("{ctx}[{idx}]");
        let obj = expect_obj(item, &pctx)?;
        check_allowed_keys(
            obj,
            &[
                "id",
                "theme",
                "a_label",
                "a_hex",
                "a_glyph",
                "a_text",
                "b_label",
                "b_hex",
                "b_glyph",
                "b_text",
                "min_delta_e",
            ],
            &pctx,
        )?;
        let id = req_non_empty_str(obj, "id", &pctx)?;
        if !seen_ids.insert(id.clone()) {
            return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} duplicate status pair id '{id}'")));
        }
        let theme = ThemeId::parse(&req_non_empty_str(obj, "theme", &pctx)?)?;
        let a_label = req_non_empty_str(obj, "a_label", &pctx)?;
        let a_color = parse_opaque_hex_rgb(&req_non_empty_str(obj, "a_hex", &pctx)?, &format!("{pctx}.a_hex"))?;
        let a_glyph = req_str_allow_empty(obj, "a_glyph", &pctx)?;
        let a_text = req_str_allow_empty(obj, "a_text", &pctx)?;
        let b_label = req_non_empty_str(obj, "b_label", &pctx)?;
        let b_color = parse_opaque_hex_rgb(&req_non_empty_str(obj, "b_hex", &pctx)?, &format!("{pctx}.b_hex"))?;
        let b_glyph = req_str_allow_empty(obj, "b_glyph", &pctx)?;
        let b_text = req_str_allow_empty(obj, "b_text", &pctx)?;

        let min_delta_e = match obj.get("min_delta_e") {
            None | Some(CValue::Null) => MIN_CVD_DELTA_E_FLOOR,
            Some(v) => {
                let n = expect_finite_f64(v, &format!("{pctx} 'min_delta_e'"))?;
                if n + 1e-9 < MIN_CVD_DELTA_E_FLOOR {
                    return Err(NorthStarError::new(
                        "NS-ANTI-GAME",
                        format!("{pctx} ('{id}') min_delta_e={n} weakens mandatory floor {MIN_CVD_DELTA_E_FLOOR}"),
                    ));
                }
                n
            }
        };

        pairs.push(StatusCvdPair {
            id,
            theme: theme.as_str().to_owned(),
            a_label,
            a_color,
            a_glyph,
            a_text,
            b_label,
            b_color,
            b_glyph,
            b_text,
            min_delta_e,
        });
    }

    Ok(pairs)
}

// ------------------------------------------------------------------ 3D callouts parsing

fn parse_callouts_json(val: &CValue) -> Result<Vec<Callout3d>, NorthStarError> {
    let ctx = "callouts_path";
    let arr = match val {
        CValue::Arr(a) => a,
        CValue::Obj(obj) => {
            check_allowed_keys(obj, &["schema", "callouts"], ctx)?;
            if let Some(sv) = obj.get("schema") {
                if !matches!(sv, CValue::Null) {
                    let s = expect_exact_u32(sv, "callouts_path 'schema'")?;
                    if s != AUDIT_UI_SCHEMA {
                        return Err(NorthStarError::new(
                            "NS-CONFIG",
                            format!("callouts_path schema must be {AUDIT_UI_SCHEMA}, got {s}"),
                        ));
                    }
                }
            }
            match obj.get("callouts") {
                Some(CValue::Arr(a)) => a,
                _ => return Err(NorthStarError::new("NS-CONFIG", "callouts_path missing 'callouts' array")),
            }
        }
        _ => return Err(NorthStarError::new("NS-CONFIG", "callouts_path must be a JSON array or object")),
    };

    if arr.is_empty() {
        return Err(NorthStarError::new("NS-ANTI-GAME", "callouts_path declares zero callouts"));
    }

    let mut out = Vec::with_capacity(arr.len());
    let mut seen_ids = BTreeSet::new();
    for (idx, item) in arr.iter().enumerate() {
        let cctx = format!("callouts[{idx}]");
        let obj = expect_obj(item, &cctx)?;
        check_allowed_keys(obj, &["id", "box_rect", "anchor", "tip"], &cctx)?;
        let id = req_non_empty_str(obj, "id", &cctx)?;
        if !seen_ids.insert(id.clone()) {
            return Err(NorthStarError::new("NS-CONFIG", format!("duplicate callout id '{id}'")));
        }
        let rect_val = obj
            .get("box_rect")
            .ok_or_else(|| NorthStarError::new("NS-CONFIG", format!("{cctx} missing 'box_rect'")))?;
        let box_rect = parse_bounded_rect2d(rect_val, &format!("{cctx}.box_rect"))?;
        if !box_rect.is_valid() {
            return Err(NorthStarError::new("NS-CONFIG", format!("{cctx}.box_rect has invalid dimensions")));
        }
        let anchor = parse_point2d(
            obj.get("anchor").ok_or_else(|| NorthStarError::new("NS-CONFIG", format!("{cctx} missing 'anchor'")))?,
            &format!("{cctx}.anchor"),
        )?;
        let tip = parse_point2d(
            obj.get("tip").ok_or_else(|| NorthStarError::new("NS-CONFIG", format!("{cctx} missing 'tip'")))?,
            &format!("{cctx}.tip"),
        )?;
        out.push(Callout3d { id, box_rect, anchor, tip });
    }
    Ok(out)
}

fn parse_point2d(val: &CValue, ctx: &str) -> Result<[f64; 2], NorthStarError> {
    let CValue::Arr(arr) = val else {
        return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} must be a 2-element array [x, y]")));
    };
    if arr.len() != 2 {
        return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} must have exactly 2 coordinates")));
    }
    let x = expect_bounded_coord(&arr[0], &format!("{ctx}[0]"))?;
    let y = expect_bounded_coord(&arr[1], &format!("{ctx}[1]"))?;
    Ok([x, y])
}

// ------------------------------------------------------------------ AccessKit 3-format normalizer

fn parse_a11y_json(val: &CValue, ctx: &str) -> Result<(A11yInputFormat, Vec<A11yNode>), NorthStarError> {
    let root = expect_obj(val, ctx)?;
    let Some(nodes_val) = root.get("nodes") else {
        return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} missing required 'nodes' field")));
    };

    match nodes_val {
        CValue::Obj(map) => {
            let nodes = parse_a11y_gpui_debug(root, map, ctx)?;
            Ok((A11yInputFormat::GpuiDebug, nodes))
        }
        CValue::Arr(arr) => {
            if arr.is_empty() {
                return Err(NorthStarError::new("NS-ANTI-GAME", format!("{ctx} declares zero AccessKit nodes")));
            }
            match arr.first() {
                Some(CValue::Obj(_)) => {
                    let nodes = parse_a11y_canonical(root, arr, ctx)?;
                    Ok((A11yInputFormat::Canonical, nodes))
                }
                Some(CValue::Arr(_)) => {
                    let nodes = parse_a11y_tree_update(root, arr, ctx)?;
                    Ok((A11yInputFormat::AccessKitTreeUpdate, nodes))
                }
                _ => Err(NorthStarError::new(
                    "NS-CONFIG",
                    format!("{ctx} 'nodes' array elements must be objects (canonical) or [id, node] tuples"),
                )),
            }
        }
        _ => Err(NorthStarError::new("NS-CONFIG", format!("{ctx} 'nodes' must be an array or object map"))),
    }
}

fn parse_a11y_canonical(
    root: &BTreeMap<String, CValue>,
    arr: &[CValue],
    ctx: &str,
) -> Result<Vec<A11yNode>, NorthStarError> {
    check_allowed_keys(root, &["schema", "nodes"], ctx)?;
    if let Some(sv) = root.get("schema") {
        if !matches!(sv, CValue::Null) {
            let s = expect_exact_u32(sv, &format!("{ctx} 'schema'"))?;
            if s != AUDIT_UI_SCHEMA {
                return Err(NorthStarError::new(
                    "NS-CONFIG",
                    format!("{ctx} schema must be {AUDIT_UI_SCHEMA}, got {s}"),
                ));
            }
        }
    }

    let mut nodes = Vec::with_capacity(arr.len());
    let mut ids = BTreeSet::new();
    for (idx, item) in arr.iter().enumerate() {
        let nctx = format!("{ctx}.nodes[{idx}]");
        let obj = expect_obj(item, &nctx)?;
        check_allowed_keys(
            obj,
            &["id", "parent_id", "role", "name", "interactive", "keyboard_focusable", "state_summary"],
            &nctx,
        )?;
        let id = req_non_empty_str(obj, "id", &nctx)?;
        if !ids.insert(id.clone()) {
            return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} duplicate AccessKit node id '{id}'")));
        }
        let parent_id = opt_non_empty_str(obj, "parent_id", &nctx)?;
        if parent_id.as_deref() == Some(id.as_str()) {
            return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} node '{id}' references itself as parent")));
        }
        let raw_role = req_non_empty_str(obj, "role", &nctx)?;
        let role = normalize_a11y_role(&raw_role, true, &nctx)?;
        let name = req_str_allow_empty(obj, "name", &nctx)?;
        let interactive = req_bool(obj, "interactive", &nctx)?;
        let keyboard_focusable = req_bool(obj, "keyboard_focusable", &nctx)?;
        let state_summary = req_str_allow_empty(obj, "state_summary", &nctx)?;
        nodes.push(A11yNode { id, parent_id, role, name, interactive, keyboard_focusable, state_summary });
    }

    let mut parent_of = BTreeMap::new();
    for n in &nodes {
        if let Some(pid) = &n.parent_id {
            if !ids.contains(pid) {
                return Err(NorthStarError::new(
                    "NS-CONFIG",
                    format!("{ctx} node '{}' references missing parent_id '{pid}'", n.id),
                ));
            }
            parent_of.insert(n.id.as_str(), pid.as_str());
        }
    }
    check_acyclic_parents(&ids, &parent_of, ctx)?;

    Ok(nodes)
}

fn parse_a11y_gpui_debug(
    root: &BTreeMap<String, CValue>,
    map: &BTreeMap<String, CValue>,
    ctx: &str,
) -> Result<Vec<A11yNode>, NorthStarError> {
    check_allowed_keys(root, &["root", "gpui_focus", "active_descendant_focus", "frame", "nodes"], ctx)?;
    if map.is_empty() {
        return Err(NorthStarError::new("NS-ANTI-GAME", format!("{ctx} declares zero GPUI AccessKit nodes")));
    }

    // Validate optional frame metadata (ignoring non-deterministic rendered_at for D0).
    if let Some(frame_val) = root.get("frame") {
        if !matches!(frame_val, CValue::Null) {
            let fobj = expect_obj(frame_val, &format!("{ctx}.frame"))?;
            check_allowed_keys(
                fobj,
                &[
                    "rendered_at",
                    "frame_number",
                    "window_title",
                    "node_count",
                    "tab_stop_count",
                    "viewport_size",
                    "scale_factor",
                ],
                &format!("{ctx}.frame"),
            )?;
            if let Some(rv) = fobj.get("rendered_at") {
                if !matches!(rv, CValue::Null | CValue::Str(_)) {
                    return Err(NorthStarError::new(
                        "NS-CONFIG",
                        format!("{ctx}.frame.rendered_at must be a string or null"),
                    ));
                }
            }
            for num_key in ["frame_number", "node_count", "tab_stop_count", "scale_factor"] {
                if let Some(nv) = fobj.get(num_key) {
                    if !matches!(nv, CValue::Null) {
                        let _ = expect_finite_f64(nv, &format!("{ctx}.frame.{num_key}"))?;
                    }
                }
            }
            if let Some(wt) = fobj.get("window_title") {
                if !matches!(wt, CValue::Null | CValue::Str(_)) {
                    return Err(NorthStarError::new(
                        "NS-CONFIG",
                        format!("{ctx}.frame.window_title must be a string or null"),
                    ));
                }
            }
            if let Some(vp) = fobj.get("viewport_size") {
                if !matches!(vp, CValue::Null) {
                    let vp_obj = expect_obj(vp, &format!("{ctx}.frame.viewport_size"))?;
                    check_allowed_keys(vp_obj, &["width", "height"], &format!("{ctx}.frame.viewport_size"))?;
                    if let Some(wv) = vp_obj.get("width") {
                        let _ = expect_finite_f64(wv, &format!("{ctx}.frame.viewport_size.width"))?;
                    }
                    if let Some(hv) = vp_obj.get("height") {
                        let _ = expect_finite_f64(hv, &format!("{ctx}.frame.viewport_size.height"))?;
                    }
                }
            }
        }
    }

    let root_id = opt_non_empty_str(root, "root", ctx)?;
    let gpui_focus = opt_non_empty_str(root, "gpui_focus", ctx)?;
    let active_descendant = opt_non_empty_str(root, "active_descendant_focus", ctx)?;

    let mut ids = BTreeSet::new();
    for key in map.keys() {
        if key.trim().is_empty() {
            return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} contains empty GPUI node key")));
        }
        ids.insert(key.clone());
    }
    if let Some(rid) = &root_id {
        if !ids.contains(rid) {
            return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} 'root' references missing node '{rid}'")));
        }
    }
    if let Some(fid) = &gpui_focus {
        if !ids.contains(fid) {
            return Err(NorthStarError::new(
                "NS-CONFIG",
                format!("{ctx} 'gpui_focus' references missing node '{fid}'"),
            ));
        }
    }
    if let Some(aid) = &active_descendant {
        if !ids.contains(aid) {
            return Err(NorthStarError::new(
                "NS-CONFIG",
                format!("{ctx} 'active_descendant_focus' references missing node '{aid}'"),
            ));
        }
    }

    struct RawGpuiNode {
        id: String,
        role: String,
        name: String,
        interactive: bool,
        keyboard_focusable: bool,
        state_summary: String,
    }

    let mut raw_nodes = Vec::with_capacity(map.len());
    let mut parent_of_owned: BTreeMap<String, String> = BTreeMap::new();

    for (key, val) in map {
        let nctx = format!("{ctx}.nodes['{key}']");
        let obj = expect_obj(val, &nctx)?;
        check_allowed_keys(
            obj,
            &["accesskit_id", "children", "element_id", "view", "source_location", "synthetic", "aria"],
            &nctx,
        )?;
        for str_key in ["accesskit_id", "element_id", "view", "source_location"] {
            let _ = opt_str_allow_empty(obj, str_key, &nctx)?;
        }
        let _ = opt_bool(obj, "synthetic", &nctx)?;

        if let Some(children_val) = obj.get("children") {
            if !matches!(children_val, CValue::Null) {
                let CValue::Arr(children) = children_val else {
                    return Err(NorthStarError::new("NS-CONFIG", format!("{nctx}.children must be an array")));
                };
                for (cidx, cval) in children.iter().enumerate() {
                    let CValue::Str(child_id) = cval else {
                        return Err(NorthStarError::new(
                            "NS-CONFIG",
                            format!("{nctx}.children[{cidx}] must be a string"),
                        ));
                    };
                    if child_id == key {
                        return Err(NorthStarError::new("NS-CONFIG", format!("{nctx} lists itself as a child")));
                    }
                    if !ids.contains(child_id) {
                        return Err(NorthStarError::new(
                            "NS-CONFIG",
                            format!("{nctx}.children[{cidx}] references missing node '{child_id}'"),
                        ));
                    }
                    if parent_of_owned.insert(child_id.clone(), key.clone()).is_some() {
                        return Err(NorthStarError::new(
                            "NS-CONFIG",
                            format!("{ctx} node '{child_id}' has multiple parents (DAG disallowed)"),
                        ));
                    }
                }
            }
        }

        let aria_val =
            obj.get("aria").ok_or_else(|| NorthStarError::new("NS-CONFIG", format!("{nctx} missing 'aria' object")))?;
        let aria = expect_obj(aria_val, &format!("{nctx}.aria"))?;
        check_allowed_keys(
            aria,
            &[
                "role",
                "on_action",
                "label",
                "description",
                "value",
                "keyboard_shortcut",
                "access_key",
                "placeholder",
                "tooltip",
                "role_description",
                "selected",
                "expanded",
                "toggled",
                "orientation",
                "numeric_value",
                "min_numeric_value",
                "max_numeric_value",
                "numeric_value_step",
                "level",
                "position_in_set",
                "size_of_set",
                "row_index",
                "column_index",
                "row_count",
                "column_count",
            ],
            &format!("{nctx}.aria"),
        )?;

        let raw_role = req_non_empty_str(aria, "role", &format!("{nctx}.aria"))?;
        let role = normalize_a11y_role(&raw_role, false, &format!("{nctx}.aria"))?;
        let name = opt_str_allow_empty(aria, "label", &format!("{nctx}.aria"))?.unwrap_or_default();

        let mut actions_mask = 0u32;
        if let Some(oa) = aria.get("on_action") {
            if !matches!(oa, CValue::Null) {
                let CValue::Arr(a_arr) = oa else {
                    return Err(NorthStarError::new("NS-CONFIG", format!("{nctx}.aria.on_action must be an array")));
                };
                for (aidx, aval) in a_arr.iter().enumerate() {
                    let CValue::Str(action_name) = aval else {
                        return Err(NorthStarError::new(
                            "NS-CONFIG",
                            format!("{nctx}.aria.on_action[{aidx}] must be a string"),
                        ));
                    };
                    actions_mask |= parse_action_bit(action_name, false, &format!("{nctx}.aria.on_action[{aidx}]"))?;
                }
            }
        }

        let is_focused =
            gpui_focus.as_deref() == Some(key.as_str()) || active_descendant.as_deref() == Some(key.as_str());
        let interactive = is_interactive_role(&role) || (actions_mask & INTERACTIVE_ACTION_MASK) != 0;
        let keyboard_focusable = (actions_mask & ACTION_FOCUS) != 0 || is_focused;

        let mut state_parts: Vec<String> = Vec::new();
        collect_gpui_aria_states(aria, &format!("{nctx}.aria"), &mut state_parts)?;
        if is_focused {
            state_parts.push("focused".to_owned());
        }
        state_parts.sort();
        state_parts.dedup();

        let state_summary = if !state_parts.is_empty() {
            state_parts.join(",")
        } else if interactive && !is_required_semantic_role(&role) {
            "enabled".to_owned()
        } else {
            String::new()
        };

        raw_nodes.push(RawGpuiNode { id: key.clone(), role, name, interactive, keyboard_focusable, state_summary });
    }

    let parent_of_ref: BTreeMap<&str, &str> = parent_of_owned.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    check_acyclic_parents(&ids, &parent_of_ref, ctx)?;

    let nodes = raw_nodes
        .into_iter()
        .map(|rn| {
            let parent_id = parent_of_owned.get(&rn.id).cloned();
            A11yNode {
                id: rn.id,
                parent_id,
                role: rn.role,
                name: rn.name,
                interactive: rn.interactive,
                keyboard_focusable: rn.keyboard_focusable,
                state_summary: rn.state_summary,
            }
        })
        .collect();

    Ok(nodes)
}

fn collect_gpui_aria_states(
    aria: &BTreeMap<String, CValue>,
    ctx: &str,
    out: &mut Vec<String>,
) -> Result<(), NorthStarError> {
    if let Some(b) = opt_bool(aria, "expanded", ctx)? {
        out.push(if b { "expanded".to_owned() } else { "collapsed".to_owned() });
    }
    if let Some(b) = opt_bool(aria, "selected", ctx)? {
        out.push(if b { "selected".to_owned() } else { "unselected".to_owned() });
    }
    if let Some(s) = opt_non_empty_str(aria, "toggled", ctx)? {
        out.push(format!("toggled={s}"));
    }
    if let Some(s) = opt_non_empty_str(aria, "orientation", ctx)? {
        out.push(format!("orientation={s}"));
    }
    if let Some(s) = opt_str_allow_empty(aria, "value", ctx)? {
        if !s.trim().is_empty() {
            out.push(format!("value={s}"));
        }
    }
    if let Some(s) = opt_str_allow_empty(aria, "role_description", ctx)? {
        if !s.trim().is_empty() {
            out.push(format!("role_desc={s}"));
        }
    }
    if let Some(s) = opt_str_allow_empty(aria, "description", ctx)? {
        if !s.trim().is_empty() {
            out.push(format!("desc={s}"));
        }
    }
    for opt_str_key in ["keyboard_shortcut", "access_key", "placeholder", "tooltip"] {
        let _ = opt_str_allow_empty(aria, opt_str_key, ctx)?;
    }
    for opt_num_key in ["min_numeric_value", "max_numeric_value", "numeric_value_step"] {
        let _ = opt_finite_f64(aria, opt_num_key, ctx)?;
    }
    push_opt_num_state(aria, "numeric_value", "num", ctx, out)?;
    push_opt_num_state(aria, "level", "level", ctx, out)?;
    push_opt_num_state(aria, "position_in_set", "pos", ctx, out)?;
    push_opt_num_state(aria, "size_of_set", "set_size", ctx, out)?;
    push_opt_num_state(aria, "row_index", "row", ctx, out)?;
    push_opt_num_state(aria, "column_index", "col", ctx, out)?;
    push_opt_num_state(aria, "row_count", "rows", ctx, out)?;
    push_opt_num_state(aria, "column_count", "cols", ctx, out)?;
    Ok(())
}

fn parse_a11y_tree_update(
    root: &BTreeMap<String, CValue>,
    arr: &[CValue],
    ctx: &str,
) -> Result<Vec<A11yNode>, NorthStarError> {
    check_allowed_keys(root, &["nodes", "tree", "treeId", "focus"], ctx)?;

    let tree_root_id = match root.get("tree") {
        None | Some(CValue::Null) => None,
        Some(tv) => {
            let tobj = expect_obj(tv, &format!("{ctx}.tree"))?;
            check_allowed_keys(tobj, &["root", "toolkitName", "toolkitVersion"], &format!("{ctx}.tree"))?;
            let _ = opt_str_allow_empty(tobj, "toolkitName", &format!("{ctx}.tree"))?;
            let _ = opt_str_allow_empty(tobj, "toolkitVersion", &format!("{ctx}.tree"))?;
            let rv = tobj
                .get("root")
                .ok_or_else(|| NorthStarError::new("NS-CONFIG", format!("{ctx}.tree missing 'root'")))?;
            Some(parse_node_id(rv, &format!("{ctx}.tree.root"))?)
        }
    };

    if let Some(tid) = root.get("treeId") {
        if !matches!(tid, CValue::Null | CValue::Str(_)) {
            return Err(NorthStarError::new("NS-CONFIG", format!("{ctx}.treeId must be a string or null")));
        }
    }

    let focus_id = match root.get("focus") {
        None | Some(CValue::Null) => None,
        Some(fv) => Some(parse_node_id(fv, &format!("{ctx}.focus"))?),
    };

    struct RawTupleNode {
        id: String,
        role: String,
        name: String,
        actions_mask: u32,
        child_actions_mask: u32,
        flags_mask: u32,
        disabled: bool,
        children: Vec<String>,
        active_descendant: Option<String>,
        state_parts: Vec<String>,
    }

    let mut raw_nodes = Vec::with_capacity(arr.len());
    let mut ids = BTreeSet::new();

    for (idx, entry) in arr.iter().enumerate() {
        let ectx = format!("{ctx}.nodes[{idx}]");
        let CValue::Arr(pair) = entry else {
            return Err(NorthStarError::new("NS-CONFIG", format!("{ectx} must be a [id, node] 2-element array")));
        };
        if pair.len() != 2 {
            return Err(NorthStarError::new("NS-CONFIG", format!("{ectx} must have exactly 2 elements [id, node]")));
        }
        let id = parse_node_id(&pair[0], &format!("{ectx}[0]"))?;
        if !ids.insert(id.clone()) {
            return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} duplicate AccessKit node id '{id}'")));
        }
        let nobj = expect_obj(&pair[1], &format!("{ectx}[1]"))?;
        let has_properties = nobj.contains_key("properties");

        if has_properties {
            check_allowed_keys(
                nobj,
                &["role", "actions", "childActions", "flags", "properties"],
                &format!("{ectx}[1]"),
            )?;
        } else {
            check_allowed_keys(
                nobj,
                &[
                    "role",
                    "actions",
                    "childActions",
                    "flags",
                    "children",
                    "label",
                    "name",
                    "description",
                    "value",
                    "state",
                    "stateDescription",
                    "state_summary",
                    "roleDescription",
                    "expanded",
                    "selected",
                    "toggled",
                    "orientation",
                    "level",
                    "positionInSet",
                    "position_in_set",
                    "sizeOfSet",
                    "size_of_set",
                    "rowIndex",
                    "row_index",
                    "columnIndex",
                    "column_index",
                    "rowCount",
                    "row_count",
                    "columnCount",
                    "column_count",
                    "numericValue",
                    "numeric_value",
                    "sortDirection",
                    "sort_direction",
                    "activeDescendant",
                    "bounds",
                    "authorId",
                    "disabled",
                    "readOnly",
                    "readonly",
                ],
                &format!("{ectx}[1]"),
            )?;
        }

        let raw_role = req_non_empty_str(nobj, "role", &format!("{ectx}[1]"))?;
        let role = normalize_a11y_role(&raw_role, false, &format!("{ectx}[1]"))?;

        let actions_mask = parse_actions_field(nobj.get("actions"), !has_properties, &format!("{ectx}[1].actions"))?;
        let child_actions_mask =
            parse_u32_mask(nobj.get("childActions"), VALID_ACTIONS_MASK, &format!("{ectx}[1].childActions"))?;
        let flags_mask = parse_u32_mask(nobj.get("flags"), VALID_FLAGS_MASK, &format!("{ectx}[1].flags"))?;

        let props: &BTreeMap<String, CValue> = if has_properties {
            match nobj.get("properties") {
                Some(CValue::Obj(po)) => {
                    check_allowed_keys(po, ACCESSKIT_PROPERTIES, &format!("{ectx}[1].properties"))?;
                    po
                }
                _ => {
                    return Err(NorthStarError::new("NS-CONFIG", format!("{ectx}[1].properties must be an object")));
                }
            }
        } else {
            nobj
        };
        let pctx = if has_properties { format!("{ectx}[1].properties") } else { format!("{ectx}[1]") };

        let name = if has_properties {
            opt_str_allow_empty(props, "label", &pctx)?.unwrap_or_default()
        } else {
            let lbl = opt_str_allow_empty(props, "label", &pctx)?;
            let nm = opt_str_allow_empty(props, "name", &pctx)?;
            match (lbl, nm) {
                (Some(_), Some(_)) => {
                    return Err(NorthStarError::new(
                        "NS-CONFIG",
                        format!("{pctx} cannot specify both 'label' and 'name'"),
                    ));
                }
                (Some(s), None) | (None, Some(s)) => s,
                (None, None) => String::new(),
            }
        };

        let mut children = Vec::new();
        if let Some(cval) = props.get("children") {
            if !matches!(cval, CValue::Null) {
                let CValue::Arr(carr) = cval else {
                    return Err(NorthStarError::new("NS-CONFIG", format!("{pctx}.children must be an array")));
                };
                for (cidx, item) in carr.iter().enumerate() {
                    children.push(parse_node_id(item, &format!("{pctx}.children[{cidx}]"))?);
                }
            }
        }

        let active_descendant = match props.get("activeDescendant") {
            None | Some(CValue::Null) => None,
            Some(v) => Some(parse_node_id(v, &format!("{pctx}.activeDescendant"))?),
        };

        let disabled_flat = if has_properties { false } else { opt_bool(props, "disabled", &pctx)?.unwrap_or(false) };
        let disabled = (flags_mask & FLAG_DISABLED) != 0 || disabled_flat;

        let mut state_parts = Vec::new();
        if disabled {
            state_parts.push("disabled".to_owned());
        }
        if (flags_mask & FLAG_READ_ONLY) != 0
            || (!has_properties
                && (opt_bool(props, "readOnly", &pctx)?.unwrap_or(false)
                    || opt_bool(props, "readonly", &pctx)?.unwrap_or(false)))
        {
            state_parts.push("readonly".to_owned());
        }
        if (flags_mask & FLAG_MULTISELECTABLE) != 0 {
            state_parts.push("multiselectable".to_owned());
        }
        if (flags_mask & FLAG_BUSY) != 0 {
            state_parts.push("busy".to_owned());
        }
        if (flags_mask & FLAG_REQUIRED) != 0 {
            state_parts.push("required".to_owned());
        }
        if (flags_mask & FLAG_MODAL) != 0 {
            state_parts.push("modal".to_owned());
        }
        collect_accesskit_prop_states(props, has_properties, &pctx, &mut state_parts)?;

        raw_nodes.push(RawTupleNode {
            id,
            role,
            name,
            actions_mask,
            child_actions_mask,
            flags_mask,
            disabled,
            children,
            active_descendant,
            state_parts,
        });
    }

    if let Some(rid) = &tree_root_id {
        if !ids.contains(rid) {
            return Err(NorthStarError::new("NS-CONFIG", format!("{ctx}.tree.root references missing node '{rid}'")));
        }
    }
    if let Some(fid) = &focus_id {
        if !ids.contains(fid) {
            return Err(NorthStarError::new("NS-CONFIG", format!("{ctx}.focus references missing node '{fid}'")));
        }
    }

    let mut parent_of_owned: BTreeMap<String, String> = BTreeMap::new();
    let mut child_actions_by_parent: BTreeMap<String, u32> = BTreeMap::new();

    for rn in &raw_nodes {
        child_actions_by_parent.insert(rn.id.clone(), rn.child_actions_mask);
        if let Some(ad) = &rn.active_descendant {
            if !ids.contains(ad) {
                return Err(NorthStarError::new(
                    "NS-CONFIG",
                    format!("{ctx} node '{}' activeDescendant references missing node '{ad}'", rn.id),
                ));
            }
        }
        for child_id in &rn.children {
            if child_id == &rn.id {
                return Err(NorthStarError::new(
                    "NS-CONFIG",
                    format!("{ctx} node '{}' lists itself as a child", rn.id),
                ));
            }
            if !ids.contains(child_id) {
                return Err(NorthStarError::new(
                    "NS-CONFIG",
                    format!("{ctx} node '{}' references missing child '{child_id}'", rn.id),
                ));
            }
            if parent_of_owned.insert(child_id.clone(), rn.id.clone()).is_some() {
                return Err(NorthStarError::new(
                    "NS-CONFIG",
                    format!("{ctx} node '{child_id}' has multiple parents (DAG disallowed)"),
                ));
            }
        }
    }

    let parent_of_ref: BTreeMap<&str, &str> = parent_of_owned.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    check_acyclic_parents(&ids, &parent_of_ref, ctx)?;

    // Exclude `Flag::Hidden` nodes and all of their descendants iteratively so hidden stubs
    // cannot satisfy required visible accessibility roles.
    let hidden_ids: BTreeSet<String> = {
        let children_by_id: BTreeMap<&str, &[String]> =
            raw_nodes.iter().map(|rn| (rn.id.as_str(), rn.children.as_slice())).collect();
        let mut hidden: BTreeSet<String> = BTreeSet::new();
        let mut worklist: Vec<&str> = Vec::new();
        for rn in &raw_nodes {
            if (rn.flags_mask & FLAG_HIDDEN) != 0 && hidden.insert(rn.id.clone()) {
                worklist.push(rn.id.as_str());
            }
        }
        while let Some(cur) = worklist.pop() {
            if let Some(children) = children_by_id.get(cur) {
                for child in *children {
                    if hidden.insert(child.clone()) {
                        worklist.push(child.as_str());
                    }
                }
            }
        }
        hidden
    };

    // Under WAI-ARIA 1.2 `aria-activedescendant` and upstream `accesskit::TreeUpdate` semantics,
    // only the currently focused, visible, non-disabled container may activate its
    // `activeDescendant`. When `focus` is `null` or omitted, zero containers activate an
    // `activeDescendant`.
    let mut active_descendants: BTreeSet<String> = BTreeSet::new();
    for rn in &raw_nodes {
        if let Some(ad) = &rn.active_descendant {
            if !hidden_ids.contains(&rn.id) && !rn.disabled && focus_id.as_deref() == Some(rn.id.as_str()) {
                active_descendants.insert(ad.clone());
            }
        }
    }

    let mut out = Vec::with_capacity(raw_nodes.len().saturating_sub(hidden_ids.len()));
    for mut rn in raw_nodes {
        if hidden_ids.contains(&rn.id) {
            continue;
        }
        let parent_id = parent_of_owned.get(&rn.id).cloned();
        let inherited_actions =
            parent_id.as_ref().and_then(|pid| child_actions_by_parent.get(pid).copied()).unwrap_or(0);
        let effective_actions = rn.actions_mask | inherited_actions;
        let is_focused = focus_id.as_deref() == Some(rn.id.as_str()) || active_descendants.contains(&rn.id);
        let interactive =
            !rn.disabled && (is_interactive_role(&rn.role) || (effective_actions & INTERACTIVE_ACTION_MASK) != 0);
        let keyboard_focusable = !rn.disabled && ((effective_actions & ACTION_FOCUS) != 0 || is_focused);

        if is_focused {
            rn.state_parts.push("focused".to_owned());
        }
        rn.state_parts.sort();
        rn.state_parts.dedup();
        let state_summary = if !rn.state_parts.is_empty() {
            rn.state_parts.join(",")
        } else if interactive && !is_required_semantic_role(&rn.role) {
            "enabled".to_owned()
        } else {
            String::new()
        };

        out.push(A11yNode {
            id: rn.id,
            parent_id,
            role: rn.role,
            name: rn.name,
            interactive,
            keyboard_focusable,
            state_summary,
        });
    }

    Ok(out)
}

fn collect_accesskit_prop_states(
    props: &BTreeMap<String, CValue>,
    strict_camel: bool,
    ctx: &str,
    out: &mut Vec<String>,
) -> Result<(), NorthStarError> {
    if let Some(b) = opt_bool(props, "expanded", ctx)? {
        out.push(if b { "expanded".to_owned() } else { "collapsed".to_owned() });
    }
    if let Some(b) = opt_bool(props, "selected", ctx)? {
        out.push(if b { "selected".to_owned() } else { "unselected".to_owned() });
    }
    if let Some(s) = opt_non_empty_str(props, "toggled", ctx)? {
        out.push(format!("toggled={s}"));
    }
    if let Some(s) = opt_non_empty_str(props, "orientation", ctx)? {
        out.push(format!("orientation={s}"));
    }
    if let Some(s) = opt_str_allow_empty(props, "value", ctx)? {
        if !s.trim().is_empty() {
            out.push(format!("value={s}"));
        }
    }
    if let Some(s) = opt_str_allow_empty(props, "stateDescription", ctx)? {
        if !s.trim().is_empty() {
            out.push(format!("state={s}"));
        }
    }
    if let Some(s) = opt_str_allow_empty(props, "roleDescription", ctx)? {
        if !s.trim().is_empty() {
            out.push(format!("role_desc={s}"));
        }
    }
    if let Some(s) = opt_non_empty_str(props, "sortDirection", ctx)? {
        out.push(format!("sort={s}"));
    }
    push_opt_num_state(props, "numericValue", "num", ctx, out)?;
    push_opt_num_state(props, "level", "level", ctx, out)?;
    push_opt_num_state(props, "positionInSet", "pos", ctx, out)?;
    push_opt_num_state(props, "sizeOfSet", "set_size", ctx, out)?;
    push_opt_num_state(props, "rowIndex", "row", ctx, out)?;
    push_opt_num_state(props, "columnIndex", "col", ctx, out)?;
    push_opt_num_state(props, "rowCount", "rows", ctx, out)?;
    push_opt_num_state(props, "columnCount", "cols", ctx, out)?;

    if !strict_camel {
        if let Some(s) = opt_str_allow_empty(props, "state", ctx)? {
            if !s.trim().is_empty() {
                out.push(format!("state={s}"));
            }
        }
        if let Some(s) = opt_str_allow_empty(props, "state_summary", ctx)? {
            if !s.trim().is_empty() {
                out.push(format!("state={s}"));
            }
        }
        if let Some(s) = opt_non_empty_str(props, "sort_direction", ctx)? {
            out.push(format!("sort={s}"));
        }
        push_opt_num_state(props, "numeric_value", "num", ctx, out)?;
        push_opt_num_state(props, "position_in_set", "pos", ctx, out)?;
        push_opt_num_state(props, "size_of_set", "set_size", ctx, out)?;
        push_opt_num_state(props, "row_index", "row", ctx, out)?;
        push_opt_num_state(props, "column_index", "col", ctx, out)?;
        push_opt_num_state(props, "row_count", "rows", ctx, out)?;
        push_opt_num_state(props, "column_count", "cols", ctx, out)?;
    }

    Ok(())
}

fn push_opt_num_state(
    obj: &BTreeMap<String, CValue>,
    key: &str,
    prefix: &str,
    ctx: &str,
    out: &mut Vec<String>,
) -> Result<(), NorthStarError> {
    if let Some(v) = obj.get(key) {
        if !matches!(v, CValue::Null) {
            let n = expect_finite_f64(v, &format!("{ctx}.{key}"))?;
            if n.fract() == 0.0 && n.abs() <= MAX_SAFE_JSON_INT {
                out.push(format!("{prefix}={}", n as i64));
            } else {
                out.push(format!("{prefix}={n}"));
            }
        }
    }
    Ok(())
}

fn parse_node_id(val: &CValue, ctx: &str) -> Result<String, NorthStarError> {
    match val {
        CValue::Str(s) => {
            if s.trim().is_empty() {
                return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} node id string must not be empty")));
            }
            Ok(s.clone())
        }
        CValue::Num(n) => {
            if !n.is_finite() || n.is_sign_negative() || n.fract() != 0.0 || *n > MAX_SAFE_JSON_INT {
                return Err(NorthStarError::new(
                    "NS-CONFIG",
                    format!(
                        "{ctx} numeric NodeId {n} must be an exact integer in 0..=2^53-1 (use string IDs for 64-bit hashes)"
                    ),
                ));
            }
            Ok((*n as u64).to_string())
        }
        _ => Err(NorthStarError::new("NS-CONFIG", format!("{ctx} NodeId must be a string or exact integer"))),
    }
}

fn parse_actions_field(val: Option<&CValue>, allow_array: bool, ctx: &str) -> Result<u32, NorthStarError> {
    match val {
        None | Some(CValue::Null) => Ok(0),
        Some(CValue::Num(_)) => parse_u32_mask(val, VALID_ACTIONS_MASK, ctx),
        Some(CValue::Arr(arr)) if allow_array => {
            let mut mask = 0u32;
            for (idx, item) in arr.iter().enumerate() {
                let CValue::Str(s) = item else {
                    return Err(NorthStarError::new("NS-CONFIG", format!("{ctx}[{idx}] must be an action string")));
                };
                mask |= parse_action_bit(s, true, &format!("{ctx}[{idx}]"))?;
            }
            Ok(mask)
        }
        _ => Err(NorthStarError::new("NS-CONFIG", format!("{ctx} must be a valid u32 action bitmask"))),
    }
}

fn parse_u32_mask(val: Option<&CValue>, valid_bits: u32, ctx: &str) -> Result<u32, NorthStarError> {
    match val {
        None | Some(CValue::Null) => Ok(0),
        Some(v) => {
            let mask = expect_exact_u32(v, ctx)?;
            if (mask & !valid_bits) != 0 {
                return Err(NorthStarError::new(
                    "NS-CONFIG",
                    format!("{ctx} bitmask 0x{mask:x} sets undefined bits outside 0x{valid_bits:x}"),
                ));
            }
            Ok(mask)
        }
    }
}

fn audit_a11y_checked(nodes: &[A11yNode]) -> (f64, Vec<AuditUiFinding>) {
    let (_base_pct, base_findings) = audit_a11y_tree(nodes);
    let by_id: BTreeMap<&str, &A11yNode> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut tree_anc_cache: BTreeMap<&str, bool> = BTreeMap::new();
    let mut table_anc_cache: BTreeMap<&str, bool> = BTreeMap::new();
    let mut findings: Vec<AuditUiFinding> = Vec::with_capacity(base_findings.len());
    let mut seen: BTreeSet<(&'static str, String)> = BTreeSet::new();

    for f in base_findings {
        // `p4_ergonomics::audit_a11y_tree` stops ancestor walks after 64 hops as a cycle guard.
        // Because `audit_ui` has already proven full acyclicity via `check_acyclic_parents`,
        // verify deeper valid acyclic trees in O(N log N) via per-role memoization.
        if f.code == "NS-A11Y-ORPHAN-TREEITEM"
            && has_ancestor_role_acyclic(&by_id, &f.node_id, "Tree", &mut tree_anc_cache)
        {
            continue;
        }
        if f.code == "NS-A11Y-ORPHAN-TABLECELL"
            && has_ancestor_role_acyclic(&by_id, &f.node_id, "Table", &mut table_anc_cache)
        {
            continue;
        }
        if seen.insert((f.code, f.node_id.clone())) {
            findings.push(AuditUiFinding {
                category: FindingCategory::A11y,
                code: f.code,
                subject: f.node_id,
                detail: f.detail,
            });
        }
    }

    let mut roles_present = BTreeSet::new();
    let mut checks_total = 0usize;

    for n in nodes {
        roles_present.insert(n.role.as_str());
        if n.interactive {
            checks_total += 3;
        }
        if n.role == "TreeItem" {
            checks_total += 1;
        }
        if matches!(n.role.as_str(), "Cell" | "RowHeader" | "ColumnHeader") {
            checks_total += 1;
        }
        if is_required_semantic_role(&n.role) {
            if !n.interactive {
                checks_total += 2;
            }
            if n.name.trim().is_empty() && seen.insert(("NS-A11Y-NO-NAME", n.id.clone())) {
                findings.push(AuditUiFinding {
                    category: FindingCategory::A11y,
                    code: "NS-A11Y-NO-NAME",
                    subject: n.id.clone(),
                    detail: format!("required {} node has empty accessible name", n.role),
                });
            }
            if n.state_summary.trim().is_empty() && seen.insert(("NS-A11Y-NO-STATE", n.id.clone())) {
                findings.push(AuditUiFinding {
                    category: FindingCategory::A11y,
                    code: "NS-A11Y-NO-STATE",
                    subject: n.id.clone(),
                    detail: format!("required {} node has empty accessibility state", n.role),
                });
            }
        }
    }

    for required in REQUIRED_A11Y_ROLES {
        checks_total += 1;
        if !roles_present.contains(required) && seen.insert(("NS-A11Y-MISSING-CONTAINER", required.to_owned())) {
            findings.push(AuditUiFinding {
                category: FindingCategory::A11y,
                code: "NS-A11Y-MISSING-CONTAINER",
                subject: required.to_owned(),
                detail: format!("required AccessKit role '{required}' absent from tree"),
            });
        }
    }

    let failed = findings.len();
    let passed_checks = checks_total.saturating_sub(failed);
    let raw_pct = if checks_total == 0 { 0.0 } else { round2((passed_checks as f64 / checks_total as f64) * 100.0) };
    let pct = if failed > 0 && raw_pct >= 100.0 { 99.99 } else { raw_pct };
    (pct, findings)
}

fn has_ancestor_role_acyclic<'a>(
    by_id: &BTreeMap<&'a str, &'a A11yNode>,
    node_id: &str,
    target_role: &str,
    cache: &mut BTreeMap<&'a str, bool>,
) -> bool {
    if let Some(&cached) = cache.get(node_id) {
        return cached;
    }
    let Some(start) = by_id.get(node_id) else {
        return false;
    };
    let Some(mut cur) = start.parent_id.as_deref() else {
        cache.insert(start.id.as_str(), false);
        return false;
    };
    let mut visited: Vec<&'a str> = vec![start.id.as_str()];
    let mut found = false;
    let max_hops = by_id.len();
    for _ in 0..max_hops {
        let Some(parent) = by_id.get(cur) else {
            break;
        };
        if parent.role == target_role {
            found = true;
            break;
        }
        if let Some(&cached) = cache.get(parent.id.as_str()) {
            found = cached;
            break;
        }
        visited.push(parent.id.as_str());
        match parent.parent_id.as_deref() {
            Some(next) => cur = next,
            None => break,
        }
    }
    for id in visited {
        cache.insert(id, found);
    }
    found
}

fn canonicalize_a11y_tree(label: &str, nodes: &[A11yNode]) -> CValue {
    let mut arr = Vec::with_capacity(nodes.len());
    for n in nodes {
        let mut o = BTreeMap::new();
        o.insert("id".to_owned(), CValue::Str(n.id.clone()));
        o.insert("interactive".to_owned(), CValue::Bool(n.interactive));
        o.insert("keyboard_focusable".to_owned(), CValue::Bool(n.keyboard_focusable));
        o.insert("name".to_owned(), CValue::Str(n.name.clone()));
        o.insert(
            "parent_id".to_owned(),
            match &n.parent_id {
                Some(p) => CValue::Str(p.clone()),
                None => CValue::Null,
            },
        );
        o.insert("role".to_owned(), CValue::Str(n.role.clone()));
        o.insert("state_summary".to_owned(), CValue::Str(n.state_summary.clone()));
        arr.push(CValue::Obj(o));
    }
    let mut entry = BTreeMap::new();
    entry.insert("label".to_owned(), CValue::Str(label.to_owned()));
    entry.insert("nodes".to_owned(), CValue::Arr(arr));
    CValue::Obj(entry)
}

fn is_required_semantic_role(role: &str) -> bool {
    REQUIRED_A11Y_ROLES.contains(&role)
}

fn is_interactive_role(role: &str) -> bool {
    matches!(
        role,
        "Button"
            | "DefaultButton"
            | "Link"
            | "CheckBox"
            | "RadioButton"
            | "Switch"
            | "TextInput"
            | "MultilineTextInput"
            | "SearchInput"
            | "DateInput"
            | "DateTimeInput"
            | "WeekInput"
            | "MonthInput"
            | "TimeInput"
            | "EmailInput"
            | "NumberInput"
            | "PasswordInput"
            | "PhoneNumberInput"
            | "UrlInput"
            | "ComboBox"
            | "EditableComboBox"
            | "Slider"
            | "SpinButton"
            | "Tab"
            | "MenuItem"
            | "MenuItemCheckBox"
            | "MenuItemRadio"
            | "MenuListOption"
            | "ListBoxOption"
            | "ColorWell"
            | "DisclosureTriangle"
            | "TreeItem"
    )
}

fn normalize_a11y_role(raw: &str, allow_metrology: bool, ctx: &str) -> Result<String, NorthStarError> {
    if allow_metrology && METROLOGY_ROLES.contains(&raw) {
        return Ok(raw.to_owned());
    }
    if ACCESSKIT_ROLES.contains(&raw) {
        return Ok(raw.to_owned());
    }
    // Support camelCase AccessKit serde serialization (`treeItem` -> `TreeItem`).
    if let Some(first) = raw.as_bytes().first() {
        if first.is_ascii_lowercase() {
            let mut pascal = String::with_capacity(raw.len());
            pascal.push(first.to_ascii_uppercase() as char);
            pascal.push_str(&raw[1..]);
            if ACCESSKIT_ROLES.contains(&pascal.as_str()) {
                return Ok(pascal);
            }
        }
    }
    Err(NorthStarError::new("NS-CONFIG", format!("{ctx} unknown AccessKit role '{raw}'")))
}

fn parse_action_bit(raw: &str, allow_camel: bool, ctx: &str) -> Result<u32, NorthStarError> {
    for (idx, &pascal) in ACCESSKIT_ACTIONS.iter().enumerate() {
        if raw == pascal {
            return Ok(1u32 << (idx as u32));
        }
        if allow_camel && raw.len() == pascal.len() {
            let rb = raw.as_bytes();
            let pb = pascal.as_bytes();
            if !rb.is_empty() && rb[0] == pb[0].to_ascii_lowercase() && rb[1..] == pb[1..] {
                return Ok(1u32 << (idx as u32));
            }
        }
    }
    Err(NorthStarError::new("NS-CONFIG", format!("{ctx} unknown AccessKit action '{raw}'")))
}

// ------------------------------------------------------------------ canonical report serialization

fn canonical_payload_map(report: &AuditUiReport) -> BTreeMap<String, CValue> {
    let mut frames_arr = Vec::with_capacity(report.frames.len());
    for f in &report.frames {
        let mut fo = BTreeMap::new();
        fo.insert("coverage_pct".to_owned(), CValue::Num(round2(f.coverage_pct)));
        fo.insert("findings_count".to_owned(), CValue::Num(f.findings_count as f64));
        fo.insert("height".to_owned(), CValue::Num(f64::from(f.height)));
        fo.insert("id".to_owned(), CValue::Str(f.id.clone()));
        fo.insert("regions_audited".to_owned(), CValue::Num(f.regions_audited as f64));
        fo.insert("rgba_digest".to_owned(), CValue::Str(f.rgba_digest.clone()));
        fo.insert("scale_pct".to_owned(), CValue::Num(f64::from(f.scale_pct)));
        fo.insert("theme".to_owned(), CValue::Str(f.theme.as_str().to_owned()));
        fo.insert("width".to_owned(), CValue::Num(f64::from(f.width)));
        frames_arr.push(CValue::Obj(fo));
    }

    let mut findings_arr = Vec::with_capacity(report.findings.len());
    for f in &report.findings {
        let mut fo = BTreeMap::new();
        fo.insert("category".to_owned(), CValue::Str(f.category.as_str().to_owned()));
        fo.insert("code".to_owned(), CValue::Str(f.code.to_owned()));
        fo.insert("detail".to_owned(), CValue::Str(f.detail.clone()));
        fo.insert("subject".to_owned(), CValue::Str(f.subject.clone()));
        findings_arr.push(CValue::Obj(fo));
    }

    let mut counts_obj = BTreeMap::new();
    for (k, v) in &report.finding_counts {
        counts_obj.insert(k.clone(), CValue::Num(*v as f64));
    }

    let mut root = BTreeMap::new();
    root.insert("a11y_completeness_pct".to_owned(), CValue::Num(round2(report.a11y_completeness_pct)));
    root.insert("a11y_digest".to_owned(), CValue::Str(report.a11y_digest.clone()));
    root.insert("a11y_format".to_owned(), CValue::Str(report.a11y_format.as_str().to_owned()));
    root.insert("a11y_nodes_audited".to_owned(), CValue::Num(report.a11y_nodes_audited as f64));
    root.insert("a11y_trees_audited".to_owned(), CValue::Num(report.a11y_trees_audited as f64));
    root.insert("callout_crossing_pct".to_owned(), CValue::Num(round2(report.callout_crossing_pct)));
    root.insert("callout_overlaps".to_owned(), CValue::Num(report.callout_overlaps as f64));
    root.insert("callouts_audited".to_owned(), CValue::Num(report.callouts_audited as f64));
    root.insert("cvd_moonshot_35_met".to_owned(), CValue::Bool(report.cvd_moonshot_35_met));
    root.insert("cvd_pairs_audited".to_owned(), CValue::Num(report.cvd_pairs_audited as f64));
    root.insert("finding_counts".to_owned(), CValue::Obj(counts_obj));
    root.insert("findings".to_owned(), CValue::Arr(findings_arr));
    root.insert("frames".to_owned(), CValue::Arr(frames_arr));
    root.insert("frames_audited".to_owned(), CValue::Num(report.frames_audited as f64));
    root.insert("layout_boxes_audited".to_owned(), CValue::Num(report.layout_boxes_audited as f64));
    root.insert("layout_digest".to_owned(), CValue::Str(report.layout_digest.clone()));
    root.insert("layouts_audited".to_owned(), CValue::Num(report.layouts_audited as f64));
    root.insert("manifest_digest".to_owned(), CValue::Str(report.manifest_digest.clone()));
    root.insert("matrix_complete".to_owned(), CValue::Bool(report.matrix_complete));
    root.insert(
        "min_cvd_delta_e".to_owned(),
        match report.min_cvd_delta_e {
            Some(v) => CValue::Num(round2(v)),
            None => CValue::Null,
        },
    );
    root.insert("passed".to_owned(), CValue::Bool(report.passed));
    root.insert("require_matrix".to_owned(), CValue::Bool(report.require_matrix));
    root.insert("schema".to_owned(), CValue::Num(f64::from(report.schema)));
    root.insert("suite".to_owned(), CValue::Str(report.suite.clone()));
    root
}

// ------------------------------------------------------------------ generic strict JSON helpers

fn check_acyclic_parents(
    ids: &BTreeSet<String>,
    parent_of: &BTreeMap<&str, &str>,
    ctx: &str,
) -> Result<(), NorthStarError> {
    // 0 = unvisited, 1 = visiting, 2 = verified acyclic.
    let mut state: BTreeMap<&str, u8> = BTreeMap::new();
    let mut path: Vec<&str> = Vec::new();
    for id in ids {
        let start = id.as_str();
        if state.get(start).copied().unwrap_or(0) == 2 {
            continue;
        }
        path.clear();
        let mut cur = Some(start);
        while let Some(node) = cur {
            match state.get(node).copied().unwrap_or(0) {
                1 => {
                    return Err(NorthStarError::new(
                        "NS-CONFIG",
                        format!("{ctx} contains a parent-child cycle at '{node}'"),
                    ));
                }
                2 => break,
                _ => {
                    state.insert(node, 1);
                    path.push(node);
                    cur = parent_of.get(node).copied();
                }
            }
        }
        for visited in &path {
            state.insert(*visited, 2);
        }
    }
    Ok(())
}

fn expect_obj<'a>(val: &'a CValue, ctx: &str) -> Result<&'a BTreeMap<String, CValue>, NorthStarError> {
    match val {
        CValue::Obj(obj) => Ok(obj),
        _ => Err(NorthStarError::new("NS-CONFIG", format!("{ctx} must be a JSON object"))),
    }
}

fn check_allowed_keys(obj: &BTreeMap<String, CValue>, allowed: &[&str], ctx: &str) -> Result<(), NorthStarError> {
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} contains unknown key '{key}'")));
        }
    }
    Ok(())
}

fn req_non_empty_str(obj: &BTreeMap<String, CValue>, key: &str, ctx: &str) -> Result<String, NorthStarError> {
    match obj.get(key) {
        Some(CValue::Str(s)) if !s.trim().is_empty() => Ok(s.clone()),
        Some(CValue::Str(_)) => Err(NorthStarError::new("NS-CONFIG", format!("{ctx} '{key}' must not be empty"))),
        _ => Err(NorthStarError::new("NS-CONFIG", format!("{ctx} missing string '{key}'"))),
    }
}

fn req_str_allow_empty(obj: &BTreeMap<String, CValue>, key: &str, ctx: &str) -> Result<String, NorthStarError> {
    match obj.get(key) {
        Some(CValue::Str(s)) => Ok(s.clone()),
        _ => Err(NorthStarError::new("NS-CONFIG", format!("{ctx} missing string '{key}'"))),
    }
}

fn opt_non_empty_str(obj: &BTreeMap<String, CValue>, key: &str, ctx: &str) -> Result<Option<String>, NorthStarError> {
    match obj.get(key) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Str(s)) if !s.trim().is_empty() => Ok(Some(s.clone())),
        Some(CValue::Str(_)) => Err(NorthStarError::new("NS-CONFIG", format!("{ctx} '{key}' must not be empty"))),
        _ => Err(NorthStarError::new("NS-CONFIG", format!("{ctx} '{key}' must be a string or null"))),
    }
}

fn opt_str_allow_empty(obj: &BTreeMap<String, CValue>, key: &str, ctx: &str) -> Result<Option<String>, NorthStarError> {
    match obj.get(key) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Str(s)) => Ok(Some(s.clone())),
        _ => Err(NorthStarError::new("NS-CONFIG", format!("{ctx} '{key}' must be a string or null"))),
    }
}

fn req_bool(obj: &BTreeMap<String, CValue>, key: &str, ctx: &str) -> Result<bool, NorthStarError> {
    match obj.get(key) {
        Some(CValue::Bool(b)) => Ok(*b),
        _ => Err(NorthStarError::new("NS-CONFIG", format!("{ctx} missing boolean '{key}'"))),
    }
}

fn opt_bool(obj: &BTreeMap<String, CValue>, key: &str, ctx: &str) -> Result<Option<bool>, NorthStarError> {
    match obj.get(key) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Bool(b)) => Ok(Some(*b)),
        _ => Err(NorthStarError::new("NS-CONFIG", format!("{ctx} '{key}' must be a boolean or null"))),
    }
}

fn expect_finite_f64(val: &CValue, ctx: &str) -> Result<f64, NorthStarError> {
    match val {
        CValue::Num(n) if n.is_finite() => Ok(*n),
        CValue::Num(_) => Err(NorthStarError::new("NS-CONFIG", format!("{ctx} must be finite"))),
        _ => Err(NorthStarError::new("NS-CONFIG", format!("{ctx} must be numeric"))),
    }
}

fn opt_finite_f64(obj: &BTreeMap<String, CValue>, key: &str, ctx: &str) -> Result<Option<f64>, NorthStarError> {
    match obj.get(key) {
        None | Some(CValue::Null) => Ok(None),
        Some(v) => Ok(Some(expect_finite_f64(v, &format!("{ctx}.{key}"))?)),
    }
}

fn req_finite_f64(obj: &BTreeMap<String, CValue>, key: &str, ctx: &str) -> Result<f64, NorthStarError> {
    let v = obj.get(key).ok_or_else(|| NorthStarError::new("NS-CONFIG", format!("{ctx} missing numeric '{key}'")))?;
    expect_finite_f64(v, &format!("{ctx}.{key}"))
}

fn expect_bounded_coord(val: &CValue, ctx: &str) -> Result<f64, NorthStarError> {
    let n = expect_finite_f64(val, ctx)?;
    if n.abs() > MAX_COORD_ABS {
        return Err(NorthStarError::new(
            "NS-CONFIG",
            format!("{ctx} coordinate {n} exceeds max magnitude {MAX_COORD_ABS}"),
        ));
    }
    Ok(n)
}

fn req_bounded_coord(obj: &BTreeMap<String, CValue>, key: &str, ctx: &str) -> Result<f64, NorthStarError> {
    let v = obj.get(key).ok_or_else(|| NorthStarError::new("NS-CONFIG", format!("{ctx} missing numeric '{key}'")))?;
    expect_bounded_coord(v, &format!("{ctx}.{key}"))
}

fn expect_exact_u32(val: &CValue, ctx: &str) -> Result<u32, NorthStarError> {
    let n = expect_finite_f64(val, ctx)?;
    if n.is_sign_negative() || n.fract() != 0.0 || n > f64::from(u32::MAX) {
        return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} must be an integer in 0..={}, got {n}", u32::MAX)));
    }
    Ok(n as u32)
}

fn req_exact_u32(obj: &BTreeMap<String, CValue>, key: &str, ctx: &str) -> Result<u32, NorthStarError> {
    let v = obj.get(key).ok_or_else(|| NorthStarError::new("NS-CONFIG", format!("{ctx} missing integer '{key}'")))?;
    expect_exact_u32(v, &format!("{ctx}.{key}"))
}

fn parse_rect2d(val: &CValue, ctx: &str) -> Result<Rect2d, NorthStarError> {
    let obj = expect_obj(val, ctx)?;
    check_allowed_keys(obj, &["x", "y", "w", "h"], ctx)?;
    Ok(Rect2d::new(
        req_finite_f64(obj, "x", ctx)?,
        req_finite_f64(obj, "y", ctx)?,
        req_finite_f64(obj, "w", ctx)?,
        req_finite_f64(obj, "h", ctx)?,
    ))
}

fn parse_bounded_rect2d(val: &CValue, ctx: &str) -> Result<Rect2d, NorthStarError> {
    let obj = expect_obj(val, ctx)?;
    check_allowed_keys(obj, &["x", "y", "w", "h"], ctx)?;
    let rect = Rect2d::new(
        req_bounded_coord(obj, "x", ctx)?,
        req_bounded_coord(obj, "y", ctx)?,
        req_bounded_coord(obj, "w", ctx)?,
        req_bounded_coord(obj, "h", ctx)?,
    );
    if !rect.right().is_finite() || !rect.bottom().is_finite() {
        return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} right/bottom edge is non-finite")));
    }
    Ok(rect)
}

fn parse_opaque_hex_rgb(hex: &str, ctx: &str) -> Result<Rgb8, NorthStarError> {
    if hex.len() != 7 || !hex.starts_with('#') {
        return Err(NorthStarError::new("NS-CONFIG", format!("{ctx} '{hex}' must be opaque #RRGGBB hex")));
    }
    parse_hex_rgb(hex, None)
        .ok_or_else(|| NorthStarError::new("NS-CONFIG", format!("{ctx} '{hex}' is not valid #RRGGBB hex")))
}

// ------------------------------------------------------------------ AccessKit 0.24.1 / 0.25.2 allowlists

/// Metrology-specific canonical accessibility roles (`VIZ.SHELL.A11Y.AXTREE`).
const METROLOGY_ROLES: &[&str] =
    &["value_of_record", "not_decidable", "catalogued_state", "explanation", "status_chip"];

/// Complete `accesskit 0.24.1` / `0.25.2` `Role` allowlist (182 variants, PascalCase).
const ACCESSKIT_ROLES: &[&str] = &[
    "Unknown",
    "TextRun",
    "Cell",
    "Label",
    "Image",
    "Link",
    "Row",
    "ListItem",
    "ListMarker",
    "TreeItem",
    "ListBoxOption",
    "MenuItem",
    "MenuListOption",
    "Paragraph",
    "GenericContainer",
    "CheckBox",
    "RadioButton",
    "TextInput",
    "Button",
    "DefaultButton",
    "Pane",
    "RowHeader",
    "ColumnHeader",
    "RowGroup",
    "List",
    "Table",
    "LayoutTableCell",
    "LayoutTableRow",
    "LayoutTable",
    "Switch",
    "Menu",
    "MultilineTextInput",
    "SearchInput",
    "DateInput",
    "DateTimeInput",
    "WeekInput",
    "MonthInput",
    "TimeInput",
    "EmailInput",
    "NumberInput",
    "PasswordInput",
    "PhoneNumberInput",
    "UrlInput",
    "Abbr",
    "Alert",
    "AlertDialog",
    "Application",
    "Article",
    "Audio",
    "Banner",
    "Blockquote",
    "Canvas",
    "Caption",
    "Caret",
    "Code",
    "ColorWell",
    "ComboBox",
    "EditableComboBox",
    "Complementary",
    "Comment",
    "ContentDeletion",
    "ContentInsertion",
    "ContentInfo",
    "Definition",
    "DescriptionList",
    "Details",
    "Dialog",
    "DisclosureTriangle",
    "Document",
    "EmbeddedObject",
    "Emphasis",
    "Feed",
    "FigureCaption",
    "Figure",
    "Footer",
    "Form",
    "Grid",
    "GridCell",
    "Group",
    "Header",
    "Heading",
    "Iframe",
    "IframePresentational",
    "ImeCandidate",
    "Keyboard",
    "Legend",
    "LineBreak",
    "ListBox",
    "Log",
    "Main",
    "Mark",
    "Marquee",
    "Math",
    "MenuBar",
    "MenuItemCheckBox",
    "MenuItemRadio",
    "MenuListPopup",
    "Meter",
    "Navigation",
    "Note",
    "PluginObject",
    "ProgressIndicator",
    "RadioGroup",
    "Region",
    "RootWebArea",
    "Ruby",
    "RubyAnnotation",
    "ScrollBar",
    "ScrollView",
    "Search",
    "Section",
    "SectionFooter",
    "SectionHeader",
    "Slider",
    "SpinButton",
    "Splitter",
    "Status",
    "Strong",
    "Suggestion",
    "SvgRoot",
    "Tab",
    "TabList",
    "TabPanel",
    "Term",
    "Time",
    "Timer",
    "TitleBar",
    "Toolbar",
    "Tooltip",
    "Tree",
    "TreeGrid",
    "Video",
    "WebView",
    "Window",
    "PdfActionableHighlight",
    "PdfRoot",
    "GraphicsDocument",
    "GraphicsObject",
    "GraphicsSymbol",
    "DocAbstract",
    "DocAcknowledgements",
    "DocAfterword",
    "DocAppendix",
    "DocBackLink",
    "DocBiblioEntry",
    "DocBibliography",
    "DocBiblioRef",
    "DocChapter",
    "DocColophon",
    "DocConclusion",
    "DocCover",
    "DocCredit",
    "DocCredits",
    "DocDedication",
    "DocEndnote",
    "DocEndnotes",
    "DocEpigraph",
    "DocEpilogue",
    "DocErrata",
    "DocExample",
    "DocFootnote",
    "DocForeword",
    "DocGlossary",
    "DocGlossRef",
    "DocIndex",
    "DocIntroduction",
    "DocNoteRef",
    "DocNotice",
    "DocPageBreak",
    "DocPageFooter",
    "DocPageHeader",
    "DocPageList",
    "DocPart",
    "DocPreface",
    "DocPrologue",
    "DocPullquote",
    "DocQna",
    "DocSubtitle",
    "DocTip",
    "DocToc",
    "ListGrid",
    "Terminal",
];

/// Complete `accesskit 0.24.1` / `0.25.2` `Action` allowlist (22 variants, ordered by discriminant `0..=21`).
const ACCESSKIT_ACTIONS: &[&str] = &[
    "Click",
    "Focus",
    "Blur",
    "Collapse",
    "Expand",
    "CustomAction",
    "Decrement",
    "Increment",
    "HideTooltip",
    "ShowTooltip",
    "ReplaceSelectedText",
    "ScrollDown",
    "ScrollLeft",
    "ScrollRight",
    "ScrollUp",
    "ScrollIntoView",
    "ScrollToPoint",
    "SetScrollOffset",
    "SetTextSelection",
    "SetSequentialFocusNavigationStartingPoint",
    "SetValue",
    "ShowContextMenu",
];

/// Complete `accesskit 0.25.2` `PropertyId` allowlist (87 variants, camelCase; strict superset of `accesskit 0.24.1`'s 86 variants).
const ACCESSKIT_PROPERTIES: &[&str] = &[
    "children",
    "controls",
    "details",
    "describedBy",
    "flowTo",
    "labelledBy",
    "owns",
    "radioGroup",
    "activeDescendant",
    "errorMessage",
    "inPageLinkTarget",
    "memberOf",
    "nextOnLine",
    "previousOnLine",
    "popupFor",
    "label",
    "description",
    "value",
    "accessKey",
    "authorId",
    "className",
    "fontFamily",
    "htmlId",
    "htmlTag",
    "innerHtml",
    "keyboardShortcut",
    "language",
    "placeholder",
    "roleDescription",
    "stateDescription",
    "tooltip",
    "url",
    "rowIndexText",
    "columnIndexText",
    "brailleLabel",
    "brailleRoleDescription",
    "scrollX",
    "scrollXMin",
    "scrollXMax",
    "scrollY",
    "scrollYMin",
    "scrollYMax",
    "numericValue",
    "minNumericValue",
    "maxNumericValue",
    "numericValueStep",
    "numericValueJump",
    "fontSize",
    "fontWeight",
    "rowCount",
    "columnCount",
    "rowIndex",
    "columnIndex",
    "rowSpan",
    "columnSpan",
    "level",
    "sizeOfSet",
    "positionInSet",
    "colorValue",
    "backgroundColor",
    "foregroundColor",
    "overline",
    "strikethrough",
    "underline",
    "characterLengths",
    "wordStarts",
    "characterPositions",
    "characterWidths",
    "expanded",
    "selected",
    "invalid",
    "toggled",
    "live",
    "textDirection",
    "orientation",
    "sortDirection",
    "ariaCurrent",
    "autoComplete",
    "hasPopup",
    "listStyle",
    "textAlign",
    "verticalOffset",
    "transform",
    "bounds",
    "textSelection",
    "customActions",
    "treeId",
];
