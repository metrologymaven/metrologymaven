//! Pure-Rust headless 4×4 RGBA8 + 2D layout + canonical AccessKit + Machado CVD exporter for
//! out-of-process `fid-northstar audit-ui --require-matrix --json` (`D-056`, `LAYER-TOOL`).
//!
//! Renders [`DockHost`]'s registered demo panels (`viz.viewport`, `viz.tree`, `viz.results`)
//! strictly via [`crate::theme::map`] tokens (zero literal colors here!) using an embedded
//! clean-room 8×8 printable ASCII bitmap font (`0x20..=0x7E` + fallback box).

use crate::a11y::{
    AxBounds, AxNodeSpec, AxPositionMeta, AxRole, AxTree, AxTreeBuilder, InspectionOptions, InspectionTree, WidgetId,
};
use crate::dock::host::{DockHost, DEMO_PANEL_RESULTS, DEMO_PANEL_TREE, DEMO_PANEL_VIEWPORT};
use crate::dock::statbar::{StatusBar, STATBAR_CHROME_ID};
use crate::error::ShellError;
use crate::panel::{verify_interactive_targets, MessageId, PanelId, PanelMeta, UiNode, UiRole, UiStyleToken};
use crate::theme::l10n::{Args, CatalogUiText, UiText};
use crate::theme::scale::{
    EffectiveScale, LogicalSize, MotionPolicy, OsScaleFactor, PanelScaleContext, UiScale, MATRIX_SCALES,
};
use crate::theme::{
    to_toolkit_visuals, PanelStyle, Rgb8, StatusCvdPairSpec, ThemeId, ThemeTokens, TokenBundle, ToolkitVisuals,
};
use crate::viewport::{
    sample_scene_digest, CameraState, ExternalViewportSurface as _, PresentedFrame, ProbeOutcome, SharedGpuContext,
    ViewportCacheState,
};
use fid_canon::CValue;
use fid_types::CommandId;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::Arc;

/// Required zoom scales for `fid-northstar audit-ui --require-matrix`.
pub const MATRIX_SCALES_PCT: [u16; 4] = [75, 100, 150, 200];

/// Accessibility tree wire format emitted into `a11y/<frame>.json` by `export_audit_matrix*`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum A11yExportFormat {
    /// Canonical `schema: 1` flat node list (`fid-northstar audit-ui` default, `a11y_format == "canonical"`).
    #[default]
    Canonical,
    /// Wire-exact `accesskit 0.24.1` / `0.25.2` `TreeUpdate` JSON (`a11y_format == "accesskit-tree-update"`).
    AccessKitTreeUpdate,
}

const ADVANCE_RATIO: f32 = 0.6;
const MIN_FONT_SIZE_PX: f32 = 8.0;
const MAX_FONT_SIZE_PX: f32 = 256.0;
const DEFAULT_FONT_SIZE_PX: f32 = 14.0;

fn sanitize_font_size(font_px: f32) -> f32 {
    if font_px.is_finite() {
        font_px.clamp(MIN_FONT_SIZE_PX, MAX_FONT_SIZE_PX)
    } else {
        DEFAULT_FONT_SIZE_PX
    }
}

/// Deterministic fixed tabular advance width in pixels for a given font size.
pub fn tabular_advance_px(font_size_px: f32) -> f32 {
    (sanitize_font_size(font_size_px) * ADVANCE_RATIO).round().max(6.0)
}

/// 2D axis-aligned rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect2d {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// One 2D layout box emitted into `layouts/<frame>.json` (`fid-northstar audit-ui` schema v1).
#[derive(Debug, Clone, PartialEq)]
pub struct ExportedLayoutBox {
    pub id: String,
    pub parent_id: Option<String>,
    pub rect: Rect2d,
    pub text_bounds: Option<Rect2d>,
    pub interactive: bool,
    pub kiosk_mode: bool,
    pub decimal_column: Option<(String, f64)>,
}

/// One contrast probe region emitted into `manifest.json` `frames[i].regions`.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportedProbeRegion {
    pub id: String,
    pub tag: &'static str,
    pub rect: Rect2d,
    pub min_wcag: f64,
    pub min_apca_lc: f64,
}

/// One canonical AccessKit node emitted into `a11y/<frame>.json` (`schema: 1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedA11yNode {
    pub id: String,
    pub parent_id: Option<String>,
    pub role: &'static str,
    pub name: String,
    pub interactive: bool,
    pub keyboard_focusable: bool,
    pub state_summary: String,
}

/// Complete captured layout + probes + single-frame semantic [`AxTree`] for one exported frame.
#[derive(Debug, Clone, Default)]
pub struct CapturedFrame {
    pub boxes: BTreeMap<String, ExportedLayoutBox>,
    pub probes: BTreeMap<String, ExportedProbeRegion>,
    pub a11y: Vec<ExportedA11yNode>,
    pub ax_tree: Option<AxTree>,
}

/// Summary of an exported 4×4 `audit-ui` artifact directory.
#[derive(Debug, Clone)]
pub struct ExportSummary {
    pub frames_exported: usize,
    pub status_pairs_exported: usize,
    pub probe_outcome: ProbeOutcome,
    pub manifest_digest: String,
}

/// Pure-Rust opaque RGBA8 framebuffer canvas with safe clipped rect, border, image blit, and
/// 8×8 bitmap glyph rasterization (zero external image/font crates).
pub struct RgbaCanvas {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

fn validate_canvas_u32_dims(width: u32, height: u32, context: &str, allow_zero: bool) -> Result<(), ShellError> {
    if !allow_zero && (width == 0 || height == 0) {
        return Err(ShellError::Data(format!("invalid {context} dimensions: {width}x{height}")));
    }
    let total_pixels = u64::from(width).saturating_mul(u64::from(height));
    if width > crate::viewport::MAX_VIEWPORT_DIM
        || height > crate::viewport::MAX_VIEWPORT_DIM
        || total_pixels > crate::viewport::MAX_VIEWPORT_PIXELS
    {
        return Err(ShellError::Data(format!(
            "{context} {width}x{height} exceeds viewport limits ({} dim / {} px)",
            crate::viewport::MAX_VIEWPORT_DIM,
            crate::viewport::MAX_VIEWPORT_PIXELS
        )));
    }
    Ok(())
}

/// Validates finite positive canvas dimensions against [`crate::viewport::MAX_VIEWPORT_DIM`] and
/// [`crate::viewport::MAX_VIEWPORT_PIXELS`], preserving bit-identical conversion on all valid sizes.
fn validate_canvas_dims(width_f: f64, height_f: f64, context: &str) -> Result<(u32, u32), ShellError> {
    if !width_f.is_finite() || !height_f.is_finite() || width_f < 1.0 || height_f < 1.0 {
        return Err(ShellError::Data(format!("invalid {context} dimensions: {width_f}x{height_f}")));
    }
    let max_dim_f = f64::from(crate::viewport::MAX_VIEWPORT_DIM);
    if width_f > max_dim_f || height_f > max_dim_f {
        return Err(ShellError::Data(format!(
            "{context} {width_f}x{height_f} exceeds viewport limits ({} dim / {} px)",
            crate::viewport::MAX_VIEWPORT_DIM,
            crate::viewport::MAX_VIEWPORT_PIXELS
        )));
    }
    let width =
        u32::try_from(width_f as u64).map_err(|_| ShellError::Data(format!("{context} width overflow: {width_f}")))?;
    let height = u32::try_from(height_f as u64)
        .map_err(|_| ShellError::Data(format!("{context} height overflow: {height_f}")))?;
    validate_canvas_u32_dims(width, height, context, false)?;
    Ok((width, height))
}

impl RgbaCanvas {
    /// Allocates a `width × height` RGBA8 canvas filled with `bg`, bounded by
    /// [`crate::viewport::MAX_VIEWPORT_DIM`] and [`crate::viewport::MAX_VIEWPORT_PIXELS`].
    pub fn new(width: u32, height: u32, bg: Rgb8) -> Result<Self, ShellError> {
        validate_canvas_u32_dims(width, height, "canvas", true)?;
        let len = usize::try_from(width)
            .ok()
            .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
            .and_then(|p| p.checked_mul(4))
            .ok_or_else(|| ShellError::Data(format!("canvas dimensions overflow: {width}x{height}")))?;
        let mut pixels = vec![0u8; len];
        let rgb = bg.to_array();
        for px in pixels.chunks_exact_mut(4) {
            px[0] = rgb[0];
            px[1] = rgb[1];
            px[2] = rgb[2];
            px[3] = 255;
        }
        Ok(Self { width, height, pixels })
    }

    /// Canvas width in pixels.
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Canvas height in pixels.
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Raw packed RGBA8 bytes (`width * height * 4`).
    pub fn as_bytes(&self) -> &[u8] {
        &self.pixels
    }

    /// Fills a solid rectangle clamped strictly inside canvas bounds.
    pub fn fill_rect(&mut self, rect: Rect2d, color: Rgb8) {
        let rgb = color.to_array();
        let x0 = clamp_coord(rect.x, self.width);
        let y0 = clamp_coord(rect.y, self.height);
        let x1 = clamp_coord(rect.x + rect.w, self.width);
        let y1 = clamp_coord(rect.y + rect.h, self.height);
        let stride = self.width as usize;
        for y in y0..y1 {
            for x in x0..x1 {
                self.put_px(stride, x, y, rgb);
            }
        }
    }

    /// Draws a 1 px solid border on the outer perimeter of `rect`.
    pub fn stroke_rect(&mut self, rect: Rect2d, color: Rgb8) {
        let rgb = color.to_array();
        let x0 = clamp_coord(rect.x, self.width);
        let y0 = clamp_coord(rect.y, self.height);
        let x1 = clamp_coord(rect.x + rect.w, self.width);
        let y1 = clamp_coord(rect.y + rect.h, self.height);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let stride = self.width as usize;
        for x in x0..x1 {
            self.put_px(stride, x, y0, rgb);
            self.put_px(stride, x, y1 - 1, rgb);
        }
        for y in y0..y1 {
            self.put_px(stride, x0, y, rgb);
            self.put_px(stride, x1 - 1, y, rgb);
        }
    }

    /// Blits a source RGBA8 buffer (`src_w × src_h`) into `dst` using nearest-neighbor sampling.
    pub fn blit_rgba(&mut self, dst: Rect2d, src: &[u8], src_w: u32, src_h: u32) {
        let Some(required_len) = u64::from(src_w)
            .checked_mul(u64::from(src_h))
            .and_then(|p| p.checked_mul(4))
            .and_then(|b| usize::try_from(b).ok())
        else {
            return;
        };
        if src_w == 0 || src_h == 0 || src.len() < required_len {
            return;
        }
        let x0 = clamp_coord(dst.x, self.width);
        let y0 = clamp_coord(dst.y, self.height);
        let x1 = clamp_coord(dst.x + dst.w, self.width);
        let y1 = clamp_coord(dst.y + dst.h, self.height);
        let dw = x1.saturating_sub(x0);
        let dh = y1.saturating_sub(y0);
        if dw == 0 || dh == 0 {
            return;
        }
        let stride = self.width as usize;
        let sw_u64 = u64::from(src_w);
        let sh_u64 = u64::from(src_h);
        let dw_u64 = dw as u64;
        let dh_u64 = dh as u64;
        for py in 0..dh {
            let sy = (py as u64).saturating_mul(sh_u64) / dh_u64;
            for px in 0..dw {
                let sx = (px as u64).saturating_mul(sw_u64) / dw_u64;
                let Some(sidx) = sy
                    .checked_mul(sw_u64)
                    .and_then(|o| o.checked_add(sx))
                    .and_then(|p| p.checked_mul(4))
                    .and_then(|b| usize::try_from(b).ok())
                else {
                    continue;
                };
                let Some(send) = sidx.checked_add(3) else {
                    continue;
                };
                if let Some(chunk) = src.get(sidx..send) {
                    self.put_px(stride, x0 + px, y0 + py, [chunk[0], chunk[1], chunk[2]]);
                }
            }
        }
    }

    /// Draws an ASCII string using the embedded 8×8 monochrome bitmap font at tabular `adv` pitch.
    pub fn draw_text(&mut self, x: f64, y: f64, text: &str, font_px: f32, color: Rgb8) -> Rect2d {
        if !x.is_finite() || !y.is_finite() {
            return Rect2d { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };
        }
        let fs = sanitize_font_size(font_px);
        let adv = f64::from(tabular_advance_px(fs));
        let glyph_w = (adv.round() as usize).max(6);
        let glyph_h = (f64::from(fs).round() as usize).max(8);
        let draw_w = if glyph_w >= 7 { glyph_w - 1 } else { glyph_w };
        let top_pad = glyph_h / 10;
        let draw_h = glyph_h.saturating_sub(top_pad * 2).max(1);
        let total_w = (text.chars().count() as f64) * adv;
        let bounds = Rect2d { x, y, w: total_w, h: glyph_h as f64 };
        if self.width == 0 || self.height == 0 {
            return bounds;
        }
        let w_i64 = i64::from(self.width);
        let h_i64 = i64::from(self.height);
        let y_r = y.round();
        if y_r >= (h_i64 as f64) || y_r + (glyph_h as f64) <= 0.0 {
            return bounds;
        }
        if x >= (w_i64 as f64) || (total_w.is_finite() && x + total_w <= 0.0) {
            return bounds;
        }
        let base_y = y_r as i64;
        let top_pad_i64 = top_pad as i64;
        let rgb = color.to_array();
        let stride = self.width as usize;
        let mut cursor_x = x;

        for ch in text.chars() {
            if !cursor_x.is_finite() {
                break;
            }
            let gx_r = cursor_x.round();
            if gx_r >= (w_i64 as f64) {
                break;
            }
            let code = ch as u32;
            if code != 0x20 && gx_r + (draw_w as f64) > 0.0 {
                let gx0 = gx_r as i64;
                let bitmap = glyph_bitmap_8x8(code);
                for py in 0..draw_h {
                    let Some(dst_y_i64) = base_y.checked_add(top_pad_i64).and_then(|v| v.checked_add(py as i64)) else {
                        continue;
                    };
                    if dst_y_i64 < 0 || dst_y_i64 >= h_i64 {
                        continue;
                    }
                    let Ok(dst_y) = usize::try_from(dst_y_i64) else {
                        continue;
                    };
                    let src_y = (py * 8) / draw_h;
                    let row_bits = bitmap[src_y.min(7)];
                    for px_x in 0..draw_w {
                        let src_x = (px_x * 8) / draw_w;
                        let mask = 0x80u8 >> src_x.min(7);
                        if (row_bits & mask) != 0 {
                            let Some(dst_x_i64) = gx0.checked_add(px_x as i64) else {
                                continue;
                            };
                            if dst_x_i64 >= 0 && dst_x_i64 < w_i64 {
                                if let Ok(dst_x) = usize::try_from(dst_x_i64) {
                                    self.put_px(stride, dst_x, dst_y, rgb);
                                }
                            }
                        }
                    }
                }
            }
            cursor_x += adv;
        }

        bounds
    }

    /// Draws an ASCII string using the embedded 8×8 bitmap font, strictly clipped to `clip`.
    pub fn draw_text_clipped(&mut self, x: f64, y: f64, text: &str, font_px: f32, color: Rgb8, clip: Rect2d) -> Rect2d {
        if !x.is_finite() || !y.is_finite() {
            return Rect2d { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };
        }
        let fs = sanitize_font_size(font_px);
        let adv = f64::from(tabular_advance_px(fs));
        let glyph_w = (adv.round() as usize).max(6);
        let glyph_h = (f64::from(fs).round() as usize).max(8);
        let draw_w = if glyph_w >= 7 { glyph_w - 1 } else { glyph_w };
        let top_pad = glyph_h / 10;
        let draw_h = glyph_h.saturating_sub(top_pad * 2).max(1);
        let total_w = (text.chars().count() as f64) * adv;
        let bounds = Rect2d { x, y, w: total_w, h: glyph_h as f64 };
        if self.width == 0 || self.height == 0 {
            return bounds;
        }
        let clip_x0 = clamp_coord(clip.x, self.width);
        let clip_y0 = clamp_coord(clip.y, self.height);
        let clip_x1 = clamp_coord(clip.x + clip.w, self.width);
        let clip_y1 = clamp_coord(clip.y + clip.h, self.height);
        if clip_x1 <= clip_x0 || clip_y1 <= clip_y0 {
            return bounds;
        }
        let cx0 = clip_x0 as i64;
        let cy0 = clip_y0 as i64;
        let cx1 = clip_x1 as i64;
        let cy1 = clip_y1 as i64;

        let y_r = y.round();
        if y_r >= (cy1 as f64) || y_r + (glyph_h as f64) <= (cy0 as f64) {
            return bounds;
        }
        if x >= (cx1 as f64) || (total_w.is_finite() && x + total_w <= (cx0 as f64)) {
            return bounds;
        }
        let base_y = y_r as i64;
        let top_pad_i64 = top_pad as i64;
        let rgb = color.to_array();
        let stride = self.width as usize;
        let mut cursor_x = x;

        for ch in text.chars() {
            if !cursor_x.is_finite() {
                break;
            }
            let gx_r = cursor_x.round();
            if gx_r >= (cx1 as f64) {
                break;
            }
            let code = ch as u32;
            if code != 0x20 && gx_r + (draw_w as f64) > (cx0 as f64) {
                let gx0 = gx_r as i64;
                let bitmap = glyph_bitmap_8x8(code);
                for py in 0..draw_h {
                    let Some(dst_y_i64) = base_y.checked_add(top_pad_i64).and_then(|v| v.checked_add(py as i64)) else {
                        continue;
                    };
                    if dst_y_i64 < cy0 || dst_y_i64 >= cy1 {
                        continue;
                    }
                    let Ok(dst_y) = usize::try_from(dst_y_i64) else {
                        continue;
                    };
                    let src_y = (py * 8) / draw_h;
                    let row_bits = bitmap[src_y.min(7)];
                    for px_x in 0..draw_w {
                        let src_x = (px_x * 8) / draw_w;
                        let mask = 0x80u8 >> src_x.min(7);
                        if (row_bits & mask) != 0 {
                            let Some(dst_x_i64) = gx0.checked_add(px_x as i64) else {
                                continue;
                            };
                            if dst_x_i64 >= cx0 && dst_x_i64 < cx1 {
                                if let Ok(dst_x) = usize::try_from(dst_x_i64) {
                                    self.put_px(stride, dst_x, dst_y, rgb);
                                }
                            }
                        }
                    }
                }
            }
            cursor_x += adv;
        }

        bounds
    }

    /// Draws a crisp 2 px outer focus ring immediately outside `rect` without overlapping `rect`.
    pub fn draw_focus_ring_2px(&mut self, rect: Rect2d, color: Rgb8) {
        let outer1 = Rect2d { x: rect.x - 1.0, y: rect.y - 1.0, w: rect.w + 2.0, h: rect.h + 2.0 };
        let outer2 = Rect2d { x: rect.x - 2.0, y: rect.y - 2.0, w: rect.w + 4.0, h: rect.h + 4.0 };
        self.stroke_rect(outer1, color);
        self.stroke_rect(outer2, color);
    }

    /// Reads the opaque `[r, g, b]` pixel at `(x, y)`, returning `None` if out of bounds.
    pub fn pixel_rgb(&self, x: u32, y: u32) -> Option<[u8; 3]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let idx = usize::try_from(y)
            .ok()?
            .checked_mul(usize::try_from(self.width).ok()?)?
            .checked_add(usize::try_from(x).ok()?)?
            .checked_mul(4)?;
        let chunk = self.pixels.get(idx..idx.checked_add(3)?)?;
        Some([chunk[0], chunk[1], chunk[2]])
    }

    /// Consumes the canvas and returns its packed RGBA8 framebuffer (`width * height * 4`).
    pub fn into_bytes(self) -> Vec<u8> {
        self.pixels
    }

    fn put_px(&mut self, stride: usize, x: usize, y: usize, rgb: [u8; 3]) {
        if let Some(idx) = y.checked_mul(stride).and_then(|o| o.checked_add(x)).and_then(|p| p.checked_mul(4)) {
            if let Some(end) = idx.checked_add(4) {
                if let Some(dst) = self.pixels.get_mut(idx..end) {
                    dst[0] = rgb[0];
                    dst[1] = rgb[1];
                    dst[2] = rgb[2];
                    dst[3] = 255;
                }
            }
        }
    }
}

fn clamp_coord(v: f64, limit: u32) -> usize {
    if !v.is_finite() || v <= 0.0 {
        0
    } else {
        (v.round() as usize).min(limit as usize)
    }
}

/// Exports all 16 `(theme, scale_pct)` RGBA8 frames (`MATRIX_SCALES_PCT = [75, 100, 150, 200]`
/// at `os_scale = 1.0`), 16 layout JSONs, 16 canonical AccessKit JSONs, `status_pairs.json`, and
/// `manifest.json` (`suite: "fid-shell"`) into `out_dir`.
pub fn export_audit_matrix(repo_root: &Path, out_dir: &Path) -> Result<ExportSummary, ShellError> {
    export_audit_matrix_for_scales(repo_root, out_dir, &MATRIX_SCALES, OsScaleFactor::ONE)
}

/// Exports `(theme, ui_scale)` RGBA8 frames, 2D layout JSONs, canonical AccessKit JSONs,
/// `status_pairs.json`, and `manifest.json` for every unique scale in `scales` under `os_scale`,
/// enforcing [`verify_interactive_targets`] across all registered demo panels (`VIZ.SHELL.THEME.SCALE`).
pub fn export_audit_matrix_for_scales(
    repo_root: &Path,
    out_dir: &Path,
    scales: &[UiScale],
    os_scale: OsScaleFactor,
) -> Result<ExportSummary, ShellError> {
    export_audit_matrix_with_a11y_format(repo_root, out_dir, scales, os_scale, A11yExportFormat::Canonical)
}

/// Exports `(theme, ui_scale)` RGBA8 frames, 2D layout JSONs, and single-frame [`AxTree`]
/// accessibility projections in the requested [`A11yExportFormat`] (`Canonical` or
/// `AccessKitTreeUpdate`, `REQ-VIZ.SHELL.A11Y.AXTREE-007`, `AC-4`, `AC-5`).
pub fn export_audit_matrix_with_a11y_format(
    repo_root: &Path,
    out_dir: &Path,
    scales: &[UiScale],
    os_scale: OsScaleFactor,
    a11y_format: A11yExportFormat,
) -> Result<ExportSummary, ShellError> {
    export_audit_matrix_with_l10n(
        repo_root,
        out_dir,
        scales,
        os_scale,
        a11y_format,
        CatalogUiText::bundled_english_arc(),
    )
}

/// Exports `(theme, ui_scale)` RGBA8 frames, 2D layout JSONs, and single-frame [`AxTree`]
/// accessibility projections localized via `ui_text` (`VIZ.SHELL.THEME.L10N`, `AC-1`..`AC-5`).
pub fn export_audit_matrix_with_l10n(
    repo_root: &Path,
    out_dir: &Path,
    scales: &[UiScale],
    os_scale: OsScaleFactor,
    a11y_format: A11yExportFormat,
    ui_text: Arc<dyn UiText>,
) -> Result<ExportSummary, ShellError> {
    if scales.is_empty() {
        return Err(ShellError::Data("scales slice must be non-empty".to_string()));
    }
    let mut seen_scales = BTreeSet::new();
    for &scale in scales {
        if !seen_scales.insert(scale) {
            return Err(ShellError::Data(format!("duplicate UI scale {scale} in audit-ui export")));
        }
    }

    let tokens_dir = repo_root.join("design/tokens");
    let bundle = TokenBundle::load_from_dir(&tokens_dir)?;

    let mut host = DockHost::new(1);
    host.register_demo_panels()?;

    let tree_id = PanelId::parse(DEMO_PANEL_TREE)?;
    let viewport_id = PanelId::parse(DEMO_PANEL_VIEWPORT)?;
    let results_id = PanelId::parse(DEMO_PANEL_RESULTS)?;

    let chrome = ShellChromeMessages::resolve(ui_text.as_ref())?;
    let audit_status_bar = StatusBar::sample_audit_bar();

    // Pass 1: render panel display lists, verify interactive targets, and pre-validate canvas
    // bounds across the entire `(theme, scale)` matrix BEFORE touching the GPU, creating output
    // directories, allocating any framebuffer, or writing partial files on disk.
    struct PreparedMatrixFrame<'a> {
        theme_id: ThemeId,
        tokens: &'a ThemeTokens,
        ui_scale: UiScale,
        tree_nodes: Vec<UiNode>,
        viewport_nodes: Vec<UiNode>,
        results_nodes: Vec<UiNode>,
        status_bar_nodes: Vec<UiNode>,
        layout: ShellFrameLayout,
    }

    let mut prepared = Vec::with_capacity(ThemeId::ALL.len().saturating_mul(scales.len()));
    for theme_id in ThemeId::ALL {
        let tokens = bundle.theme(theme_id)?;
        for &ui_scale in scales {
            let effective_scale = EffectiveScale::new(os_scale, ui_scale);
            let scale_ctx = PanelScaleContext::from_tokens(tokens, effective_scale, MotionPolicy::STANDARD);

            let tree_nodes = host.render_panel_with_l10n(&tree_id, scale_ctx, Arc::clone(&ui_text))?;
            let viewport_nodes = host.render_panel_with_l10n(&viewport_id, scale_ctx, Arc::clone(&ui_text))?;
            let results_nodes = host.render_panel_with_l10n(&results_id, scale_ctx, Arc::clone(&ui_text))?;
            let status_bar_nodes = audit_status_bar.render_chrome_nodes(scale_ctx, Arc::clone(&ui_text))?;

            for (panel_name, nodes) in [
                (DEMO_PANEL_TREE, &tree_nodes),
                (DEMO_PANEL_VIEWPORT, &viewport_nodes),
                (DEMO_PANEL_RESULTS, &results_nodes),
                (STATBAR_CHROME_ID, &status_bar_nodes),
            ] {
                let violations = verify_interactive_targets(nodes, scale_ctx.min_target_logical_px);
                if let Some(first) = violations.first() {
                    return Err(ShellError::Data(format!(
                        "panel {panel_name} widget {} failed minimum target size ({}x{} < {} px) for theme {} @ {}",
                        first.widget_id,
                        first.logical_size.width(),
                        first.logical_size.height(),
                        first.min_target_logical_px,
                        theme_id.as_str(),
                        ui_scale
                    )));
                }
            }

            let views = extract_panel_views(&chrome, &tree_nodes, &viewport_nodes, &results_nodes);
            let layout = compute_shell_frame_layout(tokens, scale_ctx, &chrome, &views, &status_bar_nodes)?;
            prepared.push(PreparedMatrixFrame {
                theme_id,
                tokens,
                ui_scale,
                tree_nodes,
                viewport_nodes,
                results_nodes,
                status_bar_nodes,
                layout,
            });
        }
    }

    let policy_path = repo_root.join("platform/gpu-policy.toml");
    let policy_opt = policy_path.exists().then_some(policy_path.as_path());

    let gpu_ctx = SharedGpuContext::new_headless(policy_opt)?;
    let probe_outcome = gpu_ctx.probe_outcome();
    let mut viewport = gpu_ctx.create_viewport();

    fs::create_dir_all(out_dir.join("frames"))?;
    fs::create_dir_all(out_dir.join("layouts"))?;
    fs::create_dir_all(out_dir.join("a11y"))?;

    let scene_digest = sample_scene_digest(1);
    let camera_hash = CameraState::default().hash();
    let mut frame_entries = Vec::with_capacity(prepared.len());

    for frame in prepared {
        let views = extract_panel_views(&chrome, &frame.tree_nodes, &frame.viewport_nodes, &frame.results_nodes);
        let (canvas, captured) = render_shell_frame(
            frame.tokens,
            &chrome,
            &views,
            &frame.status_bar_nodes,
            &frame.layout,
            &mut viewport,
            scene_digest,
            camera_hash,
        )?;

        let scale_pct = frame.ui_scale.percent_u16();
        let frame_id = format!("{}-{scale_pct}", frame.theme_id.as_str());
        let rgba_rel = format!("frames/{frame_id}.rgba");
        let layout_rel = format!("layouts/{frame_id}.json");
        let a11y_rel = format!("a11y/{frame_id}.json");

        let ax_tree = captured
            .ax_tree
            .as_ref()
            .ok_or_else(|| ShellError::Data(format!("frame {frame_id} missing AxTree projection")))?;
        let a11y_val = match a11y_format {
            A11yExportFormat::Canonical => ax_tree.to_canonical_a11y_cvalue(),
            A11yExportFormat::AccessKitTreeUpdate => ax_tree.to_accesskit_tree_update_cvalue(),
        };

        fs::write(out_dir.join(&rgba_rel), canvas.as_bytes())?;
        write_layout_json(&out_dir.join(&layout_rel), &captured)?;
        write_canonical_json(&out_dir.join(&a11y_rel), &a11y_val)?;

        frame_entries.push(frame_spec_to_cvalue(
            &frame_id,
            frame.theme_id,
            scale_pct,
            canvas.width(),
            canvas.height(),
            &frame.tokens.surface_base.to_hex(),
            &rgba_rel,
            &layout_rel,
            &a11y_rel,
            &captured,
        )?);
    }

    let status_pairs_rel = "status_pairs.json";
    write_canonical_json(&out_dir.join(status_pairs_rel), &status_pairs_to_cvalue(&bundle.status_pairs))?;

    let frames_exported = frame_entries.len();
    let mut manifest = BTreeMap::new();
    manifest.insert("schema".to_string(), CValue::Num(1.0));
    manifest.insert("suite".to_string(), CValue::Str("fid-shell".to_string()));
    manifest.insert("frames".to_string(), CValue::Arr(frame_entries));
    manifest.insert("status_pairs_path".to_string(), CValue::Str(status_pairs_rel.to_string()));
    let manifest_bytes = fid_canon::to_canonical_bytes(&CValue::Obj(manifest))?;
    let manifest_digest = fid_canon::digest_bytes(&manifest_bytes).to_string();
    fs::write(out_dir.join("manifest.json"), &manifest_bytes)?;

    Ok(ExportSummary {
        frames_exported,
        status_pairs_exported: bundle.status_pairs.len(),
        probe_outcome,
        manifest_digest,
    })
}

fn rect_to_ax_bounds(r: Rect2d) -> AxBounds {
    AxBounds::from_sanitized(r.x, r.y, r.w, r.h)
}

fn resolve_chrome_message(ui_text: &dyn UiText, id: &str) -> Result<(MessageId, String), ShellError> {
    let msg_id = MessageId::parse(id)?;
    let text = ui_text.message(&msg_id, &Args::empty()).into_owned();
    Ok((msg_id, text))
}

fn shell_item_width(label: &str, adv: f64, min_w: f64) -> f64 {
    ((label.chars().count() as f64) * adv + 20.0).ceil().max(min_w)
}

struct ShellChromeMessages {
    win_title: String,
    tb_title: (MessageId, String),
    sb_title: (MessageId, String),
    tb_buttons: [(&'static str, MessageId, String); 3],
    tb_chips: [(&'static str, MessageId, String, UiStyleToken); 3],
    strip_actions: [(&'static str, MessageId, String); 5],
    hud: (MessageId, String),
    tree_title: (MessageId, String),
    tree_elements: (MessageId, String),
    vp_title: (MessageId, String),
    vp_canvas: (MessageId, String),
    vp_fit: (MessageId, String),
    res_title: (MessageId, String),
    res_tbl: (MessageId, String),
}

impl ShellChromeMessages {
    /// Resolves all shell chrome strings strictly via `UiText::message` (`REQ-VIZ.SHELL.THEME.L10N-001`).
    fn resolve(ui_text: &dyn UiText) -> Result<Self, ShellError> {
        let (_, win_title) = resolve_chrome_message(ui_text, "shell.window.title")?;
        let tb_title = resolve_chrome_message(ui_text, "shell.toolbar.title")?;
        let sb_title = resolve_chrome_message(ui_text, "shell.status_bar.title")?;
        let (focus_msg_id, focus_lbl) = resolve_chrome_message(ui_text, "shell.toolbar.focus")?;
        let (lens_msg_id, lens_lbl) = resolve_chrome_message(ui_text, "shell.toolbar.dep_lens")?;
        let (save_msg_id, save_lbl) = resolve_chrome_message(ui_text, "shell.toolbar.save")?;
        let (c_ok_id, c_ok_lbl) = resolve_chrome_message(ui_text, "shell.status.conforms")?;
        let (c_nc_id, c_nc_lbl) = resolve_chrome_message(ui_text, "shell.status.nonconforms")?;
        let (c_st_id, c_st_lbl) = resolve_chrome_message(ui_text, "shell.status.stale")?;
        let (a1_id, a1_lbl) = resolve_chrome_message(ui_text, "shell.action.fit")?;
        let (a2_id, a2_lbl) = resolve_chrome_message(ui_text, "shell.action.pick")?;
        let (a3_id, a3_lbl) = resolve_chrome_message(ui_text, "shell.action.datum")?;
        let (a4_id, a4_lbl) = resolve_chrome_message(ui_text, "shell.action.position")?;
        let (a5_id, a5_lbl) = resolve_chrome_message(ui_text, "shell.action.plan")?;
        let hud = resolve_chrome_message(ui_text, "shell.hud.drf")?;
        let tree_title = resolve_chrome_message(ui_text, "panel.viz.tree.title")?;
        let tree_elements = resolve_chrome_message(ui_text, "panel.viz.tree.elements")?;
        let vp_title = resolve_chrome_message(ui_text, "panel.viz.viewport.title")?;
        let vp_canvas = resolve_chrome_message(ui_text, "panel.viz.viewport.canvas")?;
        let vp_fit = resolve_chrome_message(ui_text, "panel.viz.viewport.fit_view")?;
        let res_title = resolve_chrome_message(ui_text, "panel.viz.results.title")?;
        let res_tbl = resolve_chrome_message(ui_text, "panel.viz.results.characteristics")?;

        Ok(Self {
            win_title,
            tb_title,
            sb_title,
            tb_buttons: [
                ("shell.toolbar/focus_btn", focus_msg_id, focus_lbl),
                ("shell.toolbar/lens_btn", lens_msg_id, lens_lbl),
                ("shell.toolbar/save_btn", save_msg_id, save_lbl),
            ],
            tb_chips: [
                ("shell.toolbar/chip_conforms", c_ok_id, c_ok_lbl, UiStyleToken::StatusConforms),
                ("shell.toolbar/chip_nonconforms", c_nc_id, c_nc_lbl, UiStyleToken::StatusNonconforms),
                ("shell.toolbar/chip_stale", c_st_id, c_st_lbl, UiStyleToken::StatusStale),
            ],
            strip_actions: [
                ("viz.viewport/act_1", a1_id, a1_lbl),
                ("viz.viewport/act_2", a2_id, a2_lbl),
                ("viz.viewport/act_3", a3_id, a3_lbl),
                ("viz.viewport/act_4", a4_id, a4_lbl),
                ("viz.viewport/act_5", a5_id, a5_lbl),
            ],
            hud,
            tree_title,
            tree_elements,
            vp_title,
            vp_canvas,
            vp_fit,
            res_title,
            res_tbl,
        })
    }
}

struct ExtractedPanelViews<'a> {
    tree_title: &'a str,
    tree_elements_lbl: &'a str,
    tree_items: Vec<&'a UiNode>,
    vp_title: &'a str,
    vp_canvas_lbl: &'a str,
    vp_btn_label: &'a str,
    res_title: &'a str,
    tbl_label: &'a str,
    col_headers: Vec<&'a UiNode>,
    row_headers: Vec<&'a UiNode>,
    cells: Vec<&'a UiNode>,
}

fn extract_panel_views<'a>(
    chrome: &'a ShellChromeMessages,
    tree_nodes: &'a [UiNode],
    viewport_nodes: &'a [UiNode],
    results_nodes: &'a [UiNode],
) -> ExtractedPanelViews<'a> {
    let tree_title = tree_nodes
        .iter()
        .find(|n| n.role == UiRole::Heading && !n.label.trim().is_empty())
        .map_or(chrome.tree_title.1.as_str(), |n| n.label.as_str());
    let tree_container = tree_nodes.iter().find(|n| n.role == UiRole::Tree);
    let tree_elements_lbl = tree_container
        .filter(|n| !n.label.trim().is_empty())
        .map_or(chrome.tree_elements.1.as_str(), |n| n.label.as_str());
    let tree_items: Vec<&UiNode> =
        tree_container.map(|t| t.children.iter().filter(|c| c.role == UiRole::TreeItem).collect()).unwrap_or_default();

    let vp_title = viewport_nodes
        .iter()
        .find(|n| n.role == UiRole::Heading && !n.label.trim().is_empty())
        .map_or(chrome.vp_title.1.as_str(), |n| n.label.as_str());
    let vp_canvas_lbl = viewport_nodes
        .iter()
        .find(|n| (n.is_viewport_slot || n.role == UiRole::Canvas) && !n.label.trim().is_empty())
        .map_or(chrome.vp_canvas.1.as_str(), |n| n.label.as_str());
    let vp_btn_label = viewport_nodes
        .iter()
        .find(|n| n.role == UiRole::Button && !n.label.trim().is_empty())
        .map_or(chrome.vp_fit.1.as_str(), |n| n.label.as_str());

    let res_title = results_nodes
        .iter()
        .find(|n| n.role == UiRole::Heading && !n.label.trim().is_empty())
        .map_or(chrome.res_title.1.as_str(), |n| n.label.as_str());
    let table_container = results_nodes.iter().find(|n| n.role == UiRole::Table);
    let tbl_label =
        table_container.filter(|n| !n.label.trim().is_empty()).map_or(chrome.res_tbl.1.as_str(), |n| n.label.as_str());
    let col_headers: Vec<&UiNode> = table_container
        .map(|t| t.children.iter().filter(|c| c.role == UiRole::ColumnHeader).collect())
        .unwrap_or_default();
    let row_headers: Vec<&UiNode> = table_container
        .map(|t| t.children.iter().filter(|c| c.role == UiRole::RowHeader).collect())
        .unwrap_or_default();
    let cells: Vec<&UiNode> =
        table_container.map(|t| t.children.iter().filter(|c| c.role == UiRole::Cell).collect()).unwrap_or_default();

    ExtractedPanelViews {
        tree_title,
        tree_elements_lbl,
        tree_items,
        vp_title,
        vp_canvas_lbl,
        vp_btn_label,
        res_title,
        tbl_label,
        col_headers,
        row_headers,
        cells,
    }
}

struct ShellFrameLayout {
    scale_pct: u16,
    kiosk: bool,
    font_px: f32,
    adv: f64,
    glyph_h: f64,
    btn_h: f64,
    pad: f64,
    gap: f64,
    row_h: f64,
    hdr_h: f64,
    left_w: f64,
    right_w: f64,
    col0_w: f64,
    col1_w: f64,
    max_int_chars: usize,
    fit_btn_w: f64,
    hud_w: f64,
    tb_rect: Rect2d,
    body_y: f64,
    vp_canvas_h: f64,
    vp_pane_h: f64,
    n_rows: usize,
    body_h: f64,
    sb_rect: Rect2d,
    sb_item_rects: Vec<Rect2d>,
    win_w: u32,
    win_h: u32,
}

fn compute_shell_frame_layout(
    tokens: &ThemeTokens,
    scale_ctx: PanelScaleContext,
    chrome: &ShellChromeMessages,
    views: &ExtractedPanelViews<'_>,
    status_bar_nodes: &[UiNode],
) -> Result<ShellFrameLayout, ShellError> {
    let eff_scale = scale_ctx.effective_scale.factor();
    let scale_pct = scale_ctx.effective_scale.user_scale().percent_u16();
    let kiosk = tokens.id.is_kiosk();
    let font_px = ((scale_ctx.body_font_size_px * eff_scale).round() as f32).max(10.0);
    let adv = f64::from(tabular_advance_px(font_px));
    let glyph_h = f64::from(font_px).round().max(10.0);
    let (_btn_log, btn_phys) = scale_ctx
        .enforce_interactive_size(LogicalSize::new(scale_ctx.min_target_logical_px, scale_ctx.min_target_logical_px));
    let btn_h = f64::from(btn_phys.height).max(glyph_h + 14.0).ceil();
    let pad = (scale_ctx.space_inset_md_px * eff_scale).round().max(8.0);
    let gap = (scale_ctx.space_gap_sm_px * eff_scale).round().max(6.0);
    let row_h = (glyph_h + 12.0).ceil().max(26.0);
    let hdr_h = (glyph_h + 12.0).ceil().max(26.0);

    let mut tb_inner_w = pad * 2.0;
    for (idx, (_, _, lbl)) in chrome.tb_buttons.iter().enumerate() {
        if idx > 0 {
            tb_inner_w += gap;
        }
        tb_inner_w += shell_item_width(lbl, adv, btn_h);
    }
    for (_, _, lbl, _) in &chrome.tb_chips {
        tb_inner_w += gap + shell_item_width(lbl, adv, 40.0);
    }

    let mut strip_inner_w = 0.0;
    for (idx, (_, _, lbl)) in chrome.strip_actions.iter().enumerate() {
        if idx > 0 {
            strip_inner_w += gap;
        }
        strip_inner_w += shell_item_width(lbl, adv, btn_h);
    }

    // Dynamic localized widths across 75..=200% and +40% pseudo-locale expansion (0 clip / 0 overlap!).
    let max_tree_item_chars = views.tree_items.iter().map(|n| n.label.chars().count()).max().unwrap_or(16).max(16);
    let tree_title_chars = views.tree_title.chars().count();
    let left_w = ((max_tree_item_chars as f64) * adv + pad * 4.0 + 28.0)
        .max((tree_title_chars as f64) * adv + pad * 2.0 + 28.0)
        .ceil()
        .max(btn_h + pad * 4.0 + 24.0)
        .max(240.0);

    let max_col0_chars = views
        .col_headers
        .first()
        .map_or(0, |n| n.label.chars().count())
        .max(views.row_headers.iter().map(|n| n.label.chars().count()).max().unwrap_or(0))
        .max(16);
    let max_int_chars = views.cells.iter().map(|c| decimal_prefix_chars(&c.label)).max().unwrap_or(2);
    let max_suffix_chars = views
        .cells
        .iter()
        .map(|c| c.label.chars().count().saturating_sub(decimal_prefix_chars(&c.label)))
        .max()
        .unwrap_or(6);
    let aligned_cell_chars = max_int_chars.saturating_add(max_suffix_chars);
    let max_col1_chars = views
        .col_headers
        .get(1)
        .map_or(0, |n| n.label.chars().count())
        .max(views.cells.iter().map(|c| c.label.chars().count()).max().unwrap_or(0))
        .max(aligned_cell_chars)
        .max(14);
    let col0_w = ((max_col0_chars as f64) * adv + 28.0).ceil().max(160.0);
    let col1_w = ((max_col1_chars as f64) * adv + 28.0).ceil().max(150.0);
    let table_inner_w = col0_w + gap + col1_w;

    let fit_btn_w = shell_item_width(views.vp_btn_label, adv, btn_h);
    let hud_w = shell_item_width(&chrome.hud.1, adv, 60.0);
    let vp_row_w = fit_btn_w + gap + hud_w;
    let vp_hdr_min_w = (views.vp_title.chars().count() as f64) * adv + 28.0;
    let res_hdr_min_w = (views.res_title.chars().count() as f64) * adv + 28.0;
    let right_min_w = (strip_inner_w + pad * 2.0)
        .max(vp_row_w + pad * 2.0)
        .max(vp_hdr_min_w + pad * 2.0)
        .max(res_hdr_min_w + pad * 2.0)
        .max(table_inner_w + pad * 4.0)
        .ceil()
        .max(480.0);

    // Status-bar items flow-wrap inside the window width so floor-200 + qps-ploc stays well below
    // the 16,777,216-pixel / 64 MiB `audit-ui` cap while rejecting hostile oversized catalogs in Pass 1.
    let sb_widths: Vec<f64> = status_bar_nodes
        .iter()
        .map(|n| shell_item_width(&n.label, adv, if n.interactive { btn_h } else { 40.0 }))
        .collect();
    let sb_title_w = shell_item_width(&chrome.sb_title.1, adv, 40.0);
    let max_sb_item_w = sb_widths.iter().copied().fold(sb_title_w, f64::max);

    let base_win_w = (pad + left_w + gap + right_min_w + pad).max(pad + tb_inner_w + pad).ceil();
    let win_w_f = base_win_w.max((pad * 4.0 + max_sb_item_w).ceil()).ceil();
    let right_w = win_w_f - (pad + left_w + gap) - pad;

    let tb_rect = Rect2d { x: pad, y: pad, w: win_w_f - pad * 2.0, h: btn_h + pad * 2.0 };
    let body_y = tb_rect.y + tb_rect.h + gap;

    // Viewport pane height: heading + button + 3D canvas + HUD chip row + action strip.
    let vp_canvas_h = (220.0 * eff_scale).round().max(160.0);
    let vp_pane_h = pad + hdr_h + gap + btn_h + gap + vp_canvas_h + gap + btn_h + pad;

    // Results pane height: heading + table header + N rows.
    let n_rows = views.row_headers.len().min(views.cells.len()).max(1);
    let table_h = pad + row_h + (n_rows as f64) * (row_h + gap) + pad;
    let res_pane_h = pad + hdr_h + gap + table_h + pad;

    // Tree pane matches combined height of right column (at least enough for tree items).
    let min_tree_h = pad + hdr_h + gap + pad + (views.tree_items.len().max(1) as f64) * (btn_h + gap) + pad;
    let right_total_h = vp_pane_h + gap + res_pane_h;
    let body_h = right_total_h.max(min_tree_h);

    // Bottom provenance status bar (`shell.status_bar`) flow-wrapped across rows inside `win_w_f`.
    let sb_y = body_y + body_h + gap;
    let sb_x0 = pad * 2.0;
    let sb_inner_w = (win_w_f - pad * 4.0).max(max_sb_item_w);
    let mut sb_cx = sb_x0;
    let mut sb_row = 0usize;
    let mut sb_item_rects = Vec::with_capacity(sb_widths.len());
    for &w in &sb_widths {
        if sb_cx > sb_x0 && sb_cx + w > sb_x0 + sb_inner_w {
            sb_row += 1;
            sb_cx = sb_x0;
        }
        let y = sb_y + pad + (sb_row as f64) * (btn_h + gap);
        sb_item_rects.push(Rect2d { x: sb_cx, y, w, h: btn_h });
        sb_cx += w + gap;
    }
    let sb_rows = if sb_item_rects.is_empty() { 1 } else { sb_row + 1 };
    let sb_rows_h = (sb_rows as f64) * btn_h + ((sb_rows.saturating_sub(1)) as f64) * gap;
    let sb_rect = Rect2d { x: pad, y: sb_y, w: win_w_f - pad * 2.0, h: pad * 2.0 + sb_rows_h };

    let win_h_f = (sb_rect.y + sb_rect.h + pad).ceil();
    let (win_w, win_h) = validate_canvas_dims(win_w_f, win_h_f, "shell frame canvas")?;

    Ok(ShellFrameLayout {
        scale_pct,
        kiosk,
        font_px,
        adv,
        glyph_h,
        btn_h,
        pad,
        gap,
        row_h,
        hdr_h,
        left_w,
        right_w,
        col0_w,
        col1_w,
        max_int_chars,
        fit_btn_w,
        hud_w,
        tb_rect,
        body_y,
        vp_canvas_h,
        vp_pane_h,
        n_rows,
        body_h,
        sb_rect,
        sb_item_rects,
        win_w,
        win_h,
    })
}

#[allow(clippy::too_many_arguments)]
fn render_shell_frame(
    tokens: &ThemeTokens,
    chrome: &ShellChromeMessages,
    views: &ExtractedPanelViews<'_>,
    status_bar_nodes: &[UiNode],
    layout: &ShellFrameLayout,
    viewport: &mut crate::viewport::FidRenderViewport,
    scene_digest: [u8; 32],
    camera_hash: u64,
) -> Result<(RgbaCanvas, CapturedFrame), ShellError> {
    let ShellFrameLayout {
        scale_pct,
        kiosk,
        font_px,
        adv,
        glyph_h,
        btn_h,
        pad,
        gap,
        row_h,
        hdr_h,
        left_w,
        right_w,
        col0_w,
        col1_w,
        max_int_chars,
        fit_btn_w,
        hud_w,
        tb_rect,
        body_y,
        vp_canvas_h,
        vp_pane_h,
        n_rows,
        body_h,
        sb_rect,
        sb_item_rects,
        win_w,
        win_h,
    } = layout;
    let (
        scale_pct,
        kiosk,
        font_px,
        adv,
        glyph_h,
        btn_h,
        pad,
        gap,
        row_h,
        hdr_h,
        left_w,
        right_w,
        col0_w,
        col1_w,
        max_int_chars,
        fit_btn_w,
        hud_w,
        tb_rect,
        body_y,
        vp_canvas_h,
        vp_pane_h,
        n_rows,
        body_h,
        sb_rect,
        win_w,
        win_h,
    ) = (
        *scale_pct,
        *kiosk,
        *font_px,
        *adv,
        *glyph_h,
        *btn_h,
        *pad,
        *gap,
        *row_h,
        *hdr_h,
        *left_w,
        *right_w,
        *col0_w,
        *col1_w,
        *max_int_chars,
        *fit_btn_w,
        *hud_w,
        *tb_rect,
        *body_y,
        *vp_canvas_h,
        *vp_pane_h,
        *n_rows,
        *body_h,
        *sb_rect,
        *win_w,
        *win_h,
    );

    validate_canvas_u32_dims(win_w, win_h, "shell frame canvas", false)?;

    let item_width = |label: &str, min_w: f64| -> f64 { shell_item_width(label, adv, min_w) };
    let win_title = chrome.win_title.as_str();
    let tb_msg_id = chrome.tb_title.0.clone();
    let tb_title = chrome.tb_title.1.as_str();
    let sb_msg_id = chrome.sb_title.0.clone();
    let sb_title = chrome.sb_title.1.as_str();
    let hud_msg_id = chrome.hud.0.clone();
    let hud_lbl = chrome.hud.1.as_str();
    let tree_title_id = chrome.tree_title.0.clone();
    let tree_el_id = chrome.tree_elements.0.clone();
    let vp_title_id = chrome.vp_title.0.clone();
    let vp_canvas_id = chrome.vp_canvas.0.clone();
    let vp_fit_id = chrome.vp_fit.0.clone();
    let res_title_id = chrome.res_title.0.clone();
    let res_tbl_id = chrome.res_tbl.0.clone();

    let tree_title = views.tree_title.to_string();
    let tree_elements_lbl = views.tree_elements_lbl;
    let tree_items = &views.tree_items;
    let vp_title = views.vp_title.to_string();
    let vp_canvas_lbl = views.vp_canvas_lbl;
    let vp_btn_label = views.vp_btn_label;
    let res_title = views.res_title.to_string();
    let tbl_label = views.tbl_label;
    let col_headers = &views.col_headers;
    let row_headers = &views.row_headers;
    let cells = &views.cells;

    let mut canvas = RgbaCanvas::new(win_w, win_h, tokens.color_of(UiStyleToken::SurfaceBase))?;
    let mut cap = CapturedFrame::default();
    let min_wcag = tokens.text_min_wcag();
    let min_apca_lc = tokens.text_min_apca_lc();
    let min_status_apca_lc = tokens.status_min_apca_lc();

    // Build one single-frame semantic AxTree (`REQ-VIZ.SHELL.A11Y.AXTREE-007`) with exact layout bounds.
    let mut ax = AxTreeBuilder::with_capacity(
        win_title,
        AxBounds::from_sanitized(0.0, 0.0, f64::from(win_w), f64::from(win_h)),
        64,
    );
    ax.set_root_detail(&format!("theme={} scale={scale_pct}%", tokens.id.as_str()));
    let root_id = ax.root_id().clone();

    // Helper: draws a bordered panel box, centered text, registers layout box + inset text probe.
    let draw_labeled_box = |canvas: &mut RgbaCanvas,
                            cap: &mut CapturedFrame,
                            id: &str,
                            parent_id: Option<&str>,
                            rect: Rect2d,
                            text: &str,
                            fg_tok: UiStyleToken,
                            bg_tok: UiStyleToken,
                            border_tok: Option<UiStyleToken>,
                            interactive: bool,
                            text_x_override: Option<f64>,
                            decimal_col: Option<(String, f64)>| {
        let style = tokens.resolve_style(fg_tok, bg_tok, border_tok);
        canvas.fill_rect(rect, style.bg);
        if let Some(border) = style.border {
            canvas.stroke_rect(rect, border);
        }
        let tx = text_x_override.unwrap_or(rect.x + 8.0);
        let ty = rect.y + ((rect.h - glyph_h) / 2.0).floor().max(4.0);
        let text_bounds = canvas.draw_text(tx, ty, text, font_px, style.fg);
        // Probe region inset 2 px inside 1px borders so (x0, y0) ALWAYS samples solid `style.bg`!
        let probe_rect =
            Rect2d { x: rect.x + 2.0, y: rect.y + 2.0, w: (rect.w - 4.0).max(4.0), h: (rect.h - 4.0).max(4.0) };
        cap.boxes.insert(
            id.to_string(),
            ExportedLayoutBox {
                id: id.to_string(),
                parent_id: parent_id.map(str::to_string),
                rect,
                text_bounds: Some(text_bounds),
                interactive,
                kiosk_mode: kiosk,
                decimal_column: decimal_col,
            },
        );
        cap.probes.insert(
            format!("probe.{id}"),
            ExportedProbeRegion {
                id: format!("probe.{id}"),
                tag: "text",
                rect: probe_rect,
                min_wcag,
                min_apca_lc: if is_status_token(fg_tok) { min_status_apca_lc } else { min_apca_lc },
            },
        );
    };

    // 1. Top Toolbar
    let tb_style =
        tokens.resolve_style(UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised, Some(UiStyleToken::BorderStrong));
    canvas.fill_rect(tb_rect, tb_style.bg);
    if let Some(b) = tb_style.border {
        canvas.stroke_rect(tb_rect, b);
    }
    cap.boxes.insert(
        "shell.toolbar".to_string(),
        ExportedLayoutBox {
            id: "shell.toolbar".to_string(),
            parent_id: None,
            rect: tb_rect,
            text_bounds: None,
            interactive: false,
            kiosk_mode: kiosk,
            decimal_column: None,
        },
    );
    let mut tb_spec = AxNodeSpec::new("shell.toolbar", AxRole::Toolbar, tb_title);
    tb_spec.bounds = rect_to_ax_bounds(tb_rect);
    tb_spec.state.detail = Some("visible".to_string());
    tb_spec.attrs.message_id = Some(tb_msg_id);
    let tb_ax_id = ax.add_node(&root_id, tb_spec)?;

    let mut cx = tb_rect.x + pad;
    let cy = tb_rect.y + pad;
    for (bid, msg_id, lbl) in &chrome.tb_buttons {
        let bw = item_width(lbl, btn_h);
        let r = Rect2d { x: cx, y: cy, w: bw, h: btn_h };
        draw_labeled_box(
            &mut canvas,
            &mut cap,
            bid,
            Some("shell.toolbar"),
            r,
            lbl,
            UiStyleToken::TextPrimary,
            UiStyleToken::SurfaceBase,
            Some(UiStyleToken::BorderStrong),
            true,
            None,
            None,
        );
        let mut bspec = AxNodeSpec::new(*bid, AxRole::Button, lbl.clone());
        bspec.bounds = rect_to_ax_bounds(r);
        bspec.state.interactive = true;
        bspec.state.keyboard_focusable = true;
        bspec.state.detail = Some("enabled".to_string());
        bspec.attrs.message_id = Some(msg_id.clone());
        let _ = ax.add_node(&tb_ax_id, bspec)?;
        cx += bw + gap;
    }
    for (cid, msg_id, lbl, fg_tok) in &chrome.tb_chips {
        let cw = item_width(lbl, 40.0);
        let r = Rect2d { x: cx, y: cy, w: cw, h: btn_h };
        draw_labeled_box(
            &mut canvas,
            &mut cap,
            cid,
            Some("shell.toolbar"),
            r,
            lbl,
            *fg_tok,
            UiStyleToken::SurfaceRaised,
            Some(UiStyleToken::BorderSubtle),
            false,
            None,
            None,
        );
        let mut cspec = AxNodeSpec::new(*cid, AxRole::Status, lbl.clone());
        cspec.bounds = rect_to_ax_bounds(r);
        cspec.state.detail = Some(format!("status={lbl}"));
        cspec.attrs.message_id = Some(msg_id.clone());
        let _ = ax.add_node(&tb_ax_id, cspec)?;
        cx += cw + gap;
    }

    // 2. Left Dock Pane: `viz.tree` (Role::Tree + Role::TreeItem)
    let tree_pane = Rect2d { x: pad, y: body_y, w: left_w, h: body_h };
    canvas.fill_rect(tree_pane, tb_style.bg);
    if let Some(b) = tb_style.border {
        canvas.stroke_rect(tree_pane, b);
    }
    cap.boxes.insert(
        "viz.tree".to_string(),
        ExportedLayoutBox {
            id: "viz.tree".to_string(),
            parent_id: None,
            rect: tree_pane,
            text_bounds: None,
            interactive: false,
            kiosk_mode: kiosk,
            decimal_column: None,
        },
    );
    let mut tree_panel_spec = AxNodeSpec::new("viz.tree", AxRole::Panel, tree_title.clone());
    tree_panel_spec.bounds = rect_to_ax_bounds(tree_pane);
    tree_panel_spec.state.detail = Some("open".to_string());
    tree_panel_spec.attrs.message_id = Some(tree_title_id.clone());
    let tree_panel_ax_id = ax.add_node(&root_id, tree_panel_spec)?;

    let tree_hdr = Rect2d { x: tree_pane.x + pad, y: tree_pane.y + pad, w: tree_pane.w - pad * 2.0, h: hdr_h };
    draw_labeled_box(
        &mut canvas,
        &mut cap,
        "viz.tree/title",
        Some("viz.tree"),
        tree_hdr,
        &tree_title,
        UiStyleToken::TextPrimary,
        UiStyleToken::SurfaceBase,
        Some(UiStyleToken::BorderSubtle),
        false,
        None,
        None,
    );
    let mut tree_hdr_spec = AxNodeSpec::new("viz.tree/title", AxRole::Heading, tree_title);
    tree_hdr_spec.bounds = rect_to_ax_bounds(tree_hdr);
    tree_hdr_spec.state.detail = Some("heading".to_string());
    tree_hdr_spec.attrs.message_id = Some(tree_title_id);
    let _ = ax.add_node(&tree_panel_ax_id, tree_hdr_spec)?;

    let tree_box = Rect2d {
        x: tree_pane.x + pad,
        y: tree_hdr.y + tree_hdr.h + gap,
        w: tree_pane.w - pad * 2.0,
        h: tree_pane.h - (pad * 2.0 + hdr_h + gap),
    };
    let tree_box_style =
        tokens.resolve_style(UiStyleToken::TextPrimary, UiStyleToken::SurfaceBase, Some(UiStyleToken::BorderSubtle));
    canvas.fill_rect(tree_box, tree_box_style.bg);
    if let Some(b) = tree_box_style.border {
        canvas.stroke_rect(tree_box, b);
    }
    cap.boxes.insert(
        "viz.tree/elements".to_string(),
        ExportedLayoutBox {
            id: "viz.tree/elements".to_string(),
            parent_id: Some("viz.tree".to_string()),
            rect: tree_box,
            text_bounds: None,
            interactive: false,
            kiosk_mode: kiosk,
            decimal_column: None,
        },
    );
    let mut tree_spec = AxNodeSpec::new("viz.tree/elements", AxRole::Tree, tree_elements_lbl);
    tree_spec.bounds = rect_to_ax_bounds(tree_box);
    tree_spec.state.keyboard_focusable = true;
    tree_spec.state.detail = Some(format!("{} items", tree_items.len()));
    tree_spec.attrs.message_id = Some(tree_el_id);
    tree_spec.attrs.position = Some(AxPositionMeta {
        orientation: Some("vertical"),
        size_of_set: Some(tree_items.len() as u32),
        ..AxPositionMeta::default()
    });
    let tree_ax_id = ax.add_node(&tree_panel_ax_id, tree_spec)?;

    let mut item_y = tree_box.y + pad;
    for (idx, item) in tree_items.iter().enumerate() {
        let r = Rect2d { x: tree_box.x + pad, y: item_y, w: tree_box.w - pad * 2.0, h: btn_h };
        draw_labeled_box(
            &mut canvas,
            &mut cap,
            &item.widget_id,
            Some("viz.tree/elements"),
            r,
            &item.label,
            item.fg,
            item.bg,
            item.border,
            true,
            None,
            None,
        );
        let mut ispec = AxNodeSpec::new(item.widget_id.clone(), AxRole::TreeItem, item.label.clone());
        ispec.bounds = rect_to_ax_bounds(r);
        ispec.state.interactive = true;
        ispec.state.keyboard_focusable = true;
        ispec.state.selected = item.ax.selected.or(Some(idx == 0));
        ispec.state.detail = Some(item.state_summary.clone());
        ispec.attrs.position = Some(AxPositionMeta {
            level: Some(1),
            position_in_set: Some((idx + 1) as u32),
            size_of_set: Some(tree_items.len() as u32),
            ..AxPositionMeta::default()
        });
        let _ = ax.add_node(&tree_ax_id, ispec)?;
        item_y += btn_h + gap;
    }

    // 3. Top-Right Dock Pane: `viz.viewport` (ExternalViewportSurface + ContextActionStrip)
    let right_x = pad + left_w + gap;
    let vp_pane = Rect2d { x: right_x, y: body_y, w: right_w, h: vp_pane_h };
    canvas.fill_rect(vp_pane, tb_style.bg);
    if let Some(b) = tb_style.border {
        canvas.stroke_rect(vp_pane, b);
    }
    cap.boxes.insert(
        "viz.viewport".to_string(),
        ExportedLayoutBox {
            id: "viz.viewport".to_string(),
            parent_id: None,
            rect: vp_pane,
            text_bounds: None,
            interactive: false,
            kiosk_mode: kiosk,
            decimal_column: None,
        },
    );
    let mut vp_panel_spec = AxNodeSpec::new("viz.viewport", AxRole::Panel, vp_title.clone());
    vp_panel_spec.bounds = rect_to_ax_bounds(vp_pane);
    vp_panel_spec.state.detail = Some("open".to_string());
    vp_panel_spec.attrs.message_id = Some(vp_title_id.clone());
    let vp_panel_ax_id = ax.add_node(&root_id, vp_panel_spec)?;

    let vp_hdr = Rect2d { x: vp_pane.x + pad, y: vp_pane.y + pad, w: vp_pane.w - pad * 2.0, h: hdr_h };
    draw_labeled_box(
        &mut canvas,
        &mut cap,
        "viz.viewport/title",
        Some("viz.viewport"),
        vp_hdr,
        &vp_title,
        UiStyleToken::TextPrimary,
        UiStyleToken::SurfaceBase,
        Some(UiStyleToken::BorderSubtle),
        false,
        None,
        None,
    );
    let mut vp_hdr_spec = AxNodeSpec::new("viz.viewport/title", AxRole::Heading, vp_title);
    vp_hdr_spec.bounds = rect_to_ax_bounds(vp_hdr);
    vp_hdr_spec.state.detail = Some("heading".to_string());
    vp_hdr_spec.attrs.message_id = Some(vp_title_id);
    let _ = ax.add_node(&vp_panel_ax_id, vp_hdr_spec)?;

    let fit_btn_rect = Rect2d { x: vp_pane.x + pad, y: vp_hdr.y + vp_hdr.h + gap, w: fit_btn_w, h: btn_h };
    draw_labeled_box(
        &mut canvas,
        &mut cap,
        "viz.viewport/fit_view",
        Some("viz.viewport"),
        fit_btn_rect,
        vp_btn_label,
        UiStyleToken::TextPrimary,
        UiStyleToken::SurfaceBase,
        Some(UiStyleToken::BorderStrong),
        true,
        None,
        None,
    );
    let mut fit_spec = AxNodeSpec::new("viz.viewport/fit_view", AxRole::Button, vp_btn_label);
    fit_spec.bounds = rect_to_ax_bounds(fit_btn_rect);
    fit_spec.state.interactive = true;
    fit_spec.state.keyboard_focusable = true;
    fit_spec.state.detail = Some("enabled".to_string());
    fit_spec.attrs.command = CommandId::parse("view.fit@1").ok();
    fit_spec.attrs.message_id = Some(vp_fit_id);
    let _ = ax.add_node(&vp_panel_ax_id, fit_spec)?;

    // HUD chip beside Fit View button (zero overlap!).
    let hud_rect = Rect2d { x: fit_btn_rect.x + fit_btn_rect.w + gap, y: fit_btn_rect.y, w: hud_w, h: btn_h };
    draw_labeled_box(
        &mut canvas,
        &mut cap,
        "viz.viewport/hud_drf",
        Some("viz.viewport"),
        hud_rect,
        hud_lbl,
        UiStyleToken::TextPrimary,
        UiStyleToken::SurfaceBase,
        Some(UiStyleToken::BorderSubtle),
        false,
        None,
        None,
    );
    let mut hud_spec = AxNodeSpec::new("viz.viewport/hud_drf", AxRole::Status, hud_lbl);
    hud_spec.bounds = rect_to_ax_bounds(hud_rect);
    hud_spec.state.detail = Some("hud=drf".to_string());
    hud_spec.attrs.message_id = Some(hud_msg_id);
    let _ = ax.add_node(&vp_panel_ax_id, hud_spec)?;

    // Real ExternalViewportSurface offscreen render composited cleanly into the viewport slot.
    let vp_slot = Rect2d {
        x: vp_pane.x + pad,
        y: fit_btn_rect.y + fit_btn_rect.h + gap,
        w: vp_pane.w - pad * 2.0,
        h: vp_canvas_h,
    };
    let vp_w_u32 = (vp_slot.w.round() as u32).max(16);
    let vp_h_u32 = (vp_slot.h.round() as u32).max(16);
    let vp_palette = tokens.viewport_palette();
    let cache_state =
        ViewportCacheState { scene_digest, camera_hash, streaming_epoch: 1, physical_size: (vp_w_u32, vp_h_u32) };
    match viewport.present(cache_state, vp_palette)? {
        PresentedFrame::SoftwareRgba { rgba, size } => {
            canvas.blit_rgba(vp_slot, rgba, size.0, size.1);
        }
        PresentedFrame::GpuTextureView { .. } => {
            // Zero GPU-to-CPU readback on interactive path: draw token-derived viewport surface preview.
            canvas.fill_rect(vp_slot, tokens.color_of(UiStyleToken::SurfaceSunken));
            let ring_rect = Rect2d {
                x: vp_slot.x + vp_slot.w * 0.35,
                y: vp_slot.y + vp_slot.h * 0.25,
                w: vp_slot.w * 0.30,
                h: vp_slot.h * 0.50,
            };
            canvas.fill_rect(ring_rect, tokens.color_of(UiStyleToken::BrandAccent));
        }
    }
    canvas.stroke_rect(vp_slot, tokens.color_of(UiStyleToken::BorderStrong));
    cap.boxes.insert(
        "viz.viewport/canvas".to_string(),
        ExportedLayoutBox {
            id: "viz.viewport/canvas".to_string(),
            parent_id: Some("viz.viewport".to_string()),
            rect: vp_slot,
            text_bounds: None,
            interactive: true,
            kiosk_mode: kiosk,
            decimal_column: None,
        },
    );
    let mut canvas_spec = AxNodeSpec::new("viz.viewport/canvas", AxRole::Canvas, vp_canvas_lbl);
    canvas_spec.bounds = rect_to_ax_bounds(vp_slot);
    canvas_spec.state.interactive = true;
    canvas_spec.state.keyboard_focusable = true;
    canvas_spec.state.detail = Some(format!("{vp_w_u32}x{vp_h_u32}"));
    canvas_spec.attrs.message_id = Some(vp_canvas_id);
    let _ = ax.add_node(&vp_panel_ax_id, canvas_spec)?;

    // Contextual selection action strip buttons (1..=5).
    let mut sx = vp_pane.x + pad;
    let sy = vp_slot.y + vp_slot.h + gap;
    for (aid, msg_id, lbl) in &chrome.strip_actions {
        let aw = item_width(lbl, btn_h);
        let r = Rect2d { x: sx, y: sy, w: aw, h: btn_h };
        draw_labeled_box(
            &mut canvas,
            &mut cap,
            aid,
            Some("viz.viewport"),
            r,
            lbl,
            UiStyleToken::TextPrimary,
            UiStyleToken::SurfaceBase,
            Some(UiStyleToken::BorderStrong),
            true,
            None,
            None,
        );
        let mut aspec = AxNodeSpec::new(*aid, AxRole::Button, lbl.clone());
        aspec.bounds = rect_to_ax_bounds(r);
        aspec.state.interactive = true;
        aspec.state.keyboard_focusable = true;
        aspec.state.detail = Some("enabled".to_string());
        aspec.attrs.message_id = Some(msg_id.clone());
        let _ = ax.add_node(&vp_panel_ax_id, aspec)?;
        sx += aw + gap;
    }

    // 4. Bottom-Right Dock Pane: `viz.results` (Role::Table + ColumnHeader + RowHeader + Cell)
    let res_y = vp_pane.y + vp_pane.h + gap;
    let res_pane = Rect2d { x: right_x, y: res_y, w: right_w, h: body_h - (vp_pane.h + gap) };
    canvas.fill_rect(res_pane, tb_style.bg);
    if let Some(b) = tb_style.border {
        canvas.stroke_rect(res_pane, b);
    }
    cap.boxes.insert(
        "viz.results".to_string(),
        ExportedLayoutBox {
            id: "viz.results".to_string(),
            parent_id: None,
            rect: res_pane,
            text_bounds: None,
            interactive: false,
            kiosk_mode: kiosk,
            decimal_column: None,
        },
    );
    let mut res_panel_spec = AxNodeSpec::new("viz.results", AxRole::Panel, res_title.clone());
    res_panel_spec.bounds = rect_to_ax_bounds(res_pane);
    res_panel_spec.state.detail = Some("open".to_string());
    res_panel_spec.attrs.message_id = Some(res_title_id.clone());
    let res_panel_ax_id = ax.add_node(&root_id, res_panel_spec)?;

    let res_hdr = Rect2d { x: res_pane.x + pad, y: res_pane.y + pad, w: res_pane.w - pad * 2.0, h: hdr_h };
    draw_labeled_box(
        &mut canvas,
        &mut cap,
        "viz.results/title",
        Some("viz.results"),
        res_hdr,
        &res_title,
        UiStyleToken::TextPrimary,
        UiStyleToken::SurfaceBase,
        Some(UiStyleToken::BorderSubtle),
        false,
        None,
        None,
    );
    let mut res_hdr_spec = AxNodeSpec::new("viz.results/title", AxRole::Heading, res_title);
    res_hdr_spec.bounds = rect_to_ax_bounds(res_hdr);
    res_hdr_spec.state.detail = Some("heading".to_string());
    res_hdr_spec.attrs.message_id = Some(res_title_id);
    let _ = ax.add_node(&res_panel_ax_id, res_hdr_spec)?;

    let tbl_rect = Rect2d {
        x: res_pane.x + pad,
        y: res_hdr.y + res_hdr.h + gap,
        w: res_pane.w - pad * 2.0,
        h: res_pane.h - (pad * 2.0 + hdr_h + gap),
    };
    canvas.fill_rect(tbl_rect, tree_box_style.bg);
    if let Some(b) = tree_box_style.border {
        canvas.stroke_rect(tbl_rect, b);
    }
    cap.boxes.insert(
        "viz.results/characteristics".to_string(),
        ExportedLayoutBox {
            id: "viz.results/characteristics".to_string(),
            parent_id: Some("viz.results".to_string()),
            rect: tbl_rect,
            text_bounds: None,
            interactive: false,
            kiosk_mode: kiosk,
            decimal_column: None,
        },
    );
    let mut tbl_spec = AxNodeSpec::new("viz.results/characteristics", AxRole::Table, tbl_label);
    tbl_spec.bounds = rect_to_ax_bounds(tbl_rect);
    tbl_spec.state.keyboard_focusable = true;
    tbl_spec.state.detail = Some(format!("{n_rows} rows"));
    tbl_spec.attrs.message_id = Some(res_tbl_id);
    tbl_spec.attrs.position =
        Some(AxPositionMeta { row_count: Some(n_rows as u32), column_count: Some(2), ..AxPositionMeta::default() });
    let tbl_ax_id = ax.add_node(&res_panel_ax_id, tbl_spec)?;

    let col0_x = tbl_rect.x + pad;
    let col1_x = col0_x + col0_w + gap;
    let hdr_y = tbl_rect.y + pad;

    if let Some(c0) = col_headers.first() {
        let r = Rect2d { x: col0_x, y: hdr_y, w: col0_w, h: row_h };
        draw_labeled_box(
            &mut canvas,
            &mut cap,
            &c0.widget_id,
            Some("viz.results/characteristics"),
            r,
            &c0.label,
            c0.fg,
            c0.bg,
            c0.border,
            false,
            None,
            None,
        );
        let mut c0_spec = AxNodeSpec::new(c0.widget_id.clone(), AxRole::ColumnHeader, c0.label.clone());
        c0_spec.bounds = rect_to_ax_bounds(r);
        c0_spec.state.detail = Some(c0.state_summary.clone());
        c0_spec.attrs.message_id = c0.ax.message_id.clone();
        c0_spec.attrs.position = Some(AxPositionMeta { column_index: Some(0), ..AxPositionMeta::default() });
        let _ = ax.add_node(&tbl_ax_id, c0_spec)?;
    }
    if let Some(c1) = col_headers.get(1) {
        let r = Rect2d { x: col1_x, y: hdr_y, w: col1_w, h: row_h };
        draw_labeled_box(
            &mut canvas,
            &mut cap,
            &c1.widget_id,
            Some("viz.results/characteristics"),
            r,
            &c1.label,
            c1.fg,
            c1.bg,
            c1.border,
            false,
            None,
            None,
        );
        let mut c1_spec = AxNodeSpec::new(c1.widget_id.clone(), AxRole::ColumnHeader, c1.label.clone());
        c1_spec.bounds = rect_to_ax_bounds(r);
        c1_spec.state.detail = Some(c1.state_summary.clone());
        c1_spec.attrs.message_id = c1.ax.message_id.clone();
        c1_spec.attrs.position = Some(AxPositionMeta { column_index: Some(1), ..AxPositionMeta::default() });
        let _ = ax.add_node(&tbl_ax_id, c1_spec)?;
    }

    // Exact decimal-point X coordinate shared across all kernel-formatted measured value cells (0.0 px jitter!).
    let decimal_x = col1_x + 12.0 + (max_int_chars as f64) * adv;

    let mut ry = hdr_y + row_h + gap;
    for (ridx, (rh, cell)) in row_headers.iter().zip(cells.iter()).enumerate() {
        let rh_rect = Rect2d { x: col0_x, y: ry, w: col0_w, h: row_h };
        draw_labeled_box(
            &mut canvas,
            &mut cap,
            &rh.widget_id,
            Some("viz.results/characteristics"),
            rh_rect,
            &rh.label,
            rh.fg,
            rh.bg,
            rh.border,
            false,
            None,
            None,
        );
        let mut rh_spec = AxNodeSpec::new(rh.widget_id.clone(), AxRole::RowHeader, rh.label.clone());
        rh_spec.bounds = rect_to_ax_bounds(rh_rect);
        rh_spec.state.detail = Some(rh.state_summary.clone());
        rh_spec.attrs.position =
            Some(AxPositionMeta { row_index: Some(ridx as u32), column_index: Some(0), ..AxPositionMeta::default() });
        let _ = ax.add_node(&tbl_ax_id, rh_spec)?;

        let dot_idx = decimal_prefix_chars(&cell.label);
        let aligned_tx = decimal_x - (dot_idx as f64) * adv;
        let cell_rect = Rect2d { x: col1_x, y: ry, w: col1_w, h: row_h };
        draw_labeled_box(
            &mut canvas,
            &mut cap,
            &cell.widget_id,
            Some("viz.results/characteristics"),
            cell_rect,
            &cell.label,
            cell.fg,
            cell.bg,
            cell.border,
            false,
            Some(aligned_tx),
            cell.decimal_column.as_ref().map(|col| (col.clone(), decimal_x)),
        );
        let mut cell_spec = AxNodeSpec::new(cell.widget_id.clone(), AxRole::TableCell, cell.label.clone());
        cell_spec.bounds = rect_to_ax_bounds(cell_rect);
        cell_spec.state.read_only = true;
        cell_spec.state.detail = Some(cell.state_summary.clone());
        cell_spec.value = Some(cell.label.clone());
        cell_spec.attrs.position =
            Some(AxPositionMeta { row_index: Some(ridx as u32), column_index: Some(1), ..AxPositionMeta::default() });
        let _ = ax.add_node(&tbl_ax_id, cell_spec)?;
        ry += row_h + gap;
    }

    // 5. Bottom Provenance Status Bar (`shell.status_bar`, `VIZ.SHELL.DOCK.STATBAR`)
    canvas.fill_rect(sb_rect, tb_style.bg);
    if let Some(b) = tb_style.border {
        canvas.stroke_rect(sb_rect, b);
    }
    cap.boxes.insert(
        STATBAR_CHROME_ID.to_string(),
        ExportedLayoutBox {
            id: STATBAR_CHROME_ID.to_string(),
            parent_id: None,
            rect: sb_rect,
            text_bounds: None,
            interactive: false,
            kiosk_mode: kiosk,
            decimal_column: None,
        },
    );
    let mut sb_spec = AxNodeSpec::new(STATBAR_CHROME_ID, AxRole::Region, sb_title);
    sb_spec.bounds = rect_to_ax_bounds(sb_rect);
    sb_spec.state.detail = Some("visible".to_string());
    sb_spec.attrs.message_id = Some(sb_msg_id);
    let sb_ax_id = ax.add_node(&root_id, sb_spec)?;

    for (node, &rect) in status_bar_nodes.iter().zip(sb_item_rects.iter()) {
        draw_labeled_box(
            &mut canvas,
            &mut cap,
            &node.widget_id,
            Some(STATBAR_CHROME_ID),
            rect,
            &node.label,
            node.fg,
            node.bg,
            node.border,
            node.interactive,
            None,
            None,
        );
        let role = node.ax.role_override.unwrap_or_else(|| AxRole::from_ui_role(node.role));
        let mut nspec = AxNodeSpec::new(node.widget_id.clone(), role, node.label.clone());
        nspec.bounds = rect_to_ax_bounds(rect);
        nspec.value = node.ax.value.clone();
        nspec.state.interactive = node.interactive;
        nspec.state.keyboard_focusable = node.keyboard_focusable;
        nspec.state.live = node.ax.live;
        nspec.state.detail = Some(node.state_summary.clone());
        nspec.actions = node.ax.actions.clone();
        nspec.attrs.command = node.ax.command.clone();
        nspec.attrs.description = node.ax.description.clone();
        nspec.attrs.message_id = node.ax.message_id.clone();
        let _ = ax.add_node(&sb_ax_id, nspec)?;
    }

    let ax_tree = ax.finish(None, None)?;
    ax_tree.assert_no_duplicates()?;
    ax_tree.verify_projection_parity()?;

    cap.a11y = ax_tree
        .iter()
        .map(|n| ExportedA11yNode {
            id: n.id.as_str().to_string(),
            parent_id: n.parent_id.as_ref().map(|p| p.as_str().to_string()),
            role: n.role.as_str(),
            name: n.name.clone(),
            interactive: n.state.enabled && n.state.interactive,
            keyboard_focusable: n.state.enabled && n.state.keyboard_focusable,
            state_summary: n.state.state_summary(),
        })
        .collect();
    cap.ax_tree = Some(ax_tree);

    Ok((canvas, cap))
}

/// Writes a captured frame layout as canonical RFC 8785 schema-v1 JSON (`fid-northstar audit-ui`).
pub fn write_layout_json(path: &Path, layout: &CapturedFrame) -> Result<(), ShellError> {
    write_canonical_json(path, &layout_to_cvalue(layout))
}

fn write_canonical_json(path: &Path, val: &CValue) -> Result<(), ShellError> {
    let bytes = fid_canon::to_canonical_bytes(val)?;
    fs::write(path, bytes)?;
    Ok(())
}

fn rect_to_cvalue(r: Rect2d) -> CValue {
    let mut m = BTreeMap::new();
    m.insert("h".to_string(), CValue::Num(r.h));
    m.insert("w".to_string(), CValue::Num(r.w));
    m.insert("x".to_string(), CValue::Num(r.x));
    m.insert("y".to_string(), CValue::Num(r.y));
    CValue::Obj(m)
}

fn layout_box_to_cvalue(b: &ExportedLayoutBox) -> CValue {
    let mut m = BTreeMap::new();
    if let Some((col, x)) = &b.decimal_column {
        let mut dm = BTreeMap::new();
        dm.insert("column".to_string(), CValue::Str(col.clone()));
        dm.insert("x".to_string(), CValue::Num(*x));
        m.insert("decimal_column".to_string(), CValue::Obj(dm));
    }
    m.insert("id".to_string(), CValue::Str(b.id.clone()));
    m.insert("interactive".to_string(), CValue::Bool(b.interactive));
    m.insert("kiosk_mode".to_string(), CValue::Bool(b.kiosk_mode));
    if let Some(parent) = &b.parent_id {
        m.insert("parent_id".to_string(), CValue::Str(parent.clone()));
    }
    m.insert("rect".to_string(), rect_to_cvalue(b.rect));
    if let Some(tb) = b.text_bounds {
        m.insert("text_bounds".to_string(), rect_to_cvalue(tb));
    }
    CValue::Obj(m)
}

fn layout_to_cvalue(layout: &CapturedFrame) -> CValue {
    let boxes: Vec<CValue> = layout.boxes.values().map(layout_box_to_cvalue).collect();
    let mut root = BTreeMap::new();
    root.insert("boxes".to_string(), CValue::Arr(boxes));
    root.insert("schema".to_string(), CValue::Num(1.0));
    CValue::Obj(root)
}

fn probe_to_cvalue(p: &ExportedProbeRegion) -> CValue {
    let mut m = BTreeMap::new();
    m.insert("id".to_string(), CValue::Str(p.id.clone()));
    m.insert("min_apca_lc".to_string(), CValue::Num(p.min_apca_lc));
    m.insert("min_wcag".to_string(), CValue::Num(p.min_wcag));
    m.insert("rect".to_string(), rect_to_cvalue(p.rect));
    m.insert("tag".to_string(), CValue::Str(p.tag.to_string()));
    CValue::Obj(m)
}

#[allow(clippy::too_many_arguments)]
fn frame_spec_to_cvalue(
    frame_id: &str,
    theme_id: ThemeId,
    scale_pct: u16,
    width: u32,
    height: u32,
    bg_hex: &str,
    rgba_rel: &str,
    layout_rel: &str,
    a11y_rel: &str,
    layout: &CapturedFrame,
) -> Result<CValue, ShellError> {
    if layout.probes.is_empty() {
        return Err(ShellError::Data(format!("frame {frame_id} captured zero text probe regions")));
    }
    let regions: Vec<CValue> = layout.probes.values().map(probe_to_cvalue).collect();
    let mut m = BTreeMap::new();
    m.insert("a11y_path".to_string(), CValue::Str(a11y_rel.to_string()));
    m.insert("bg_hex".to_string(), CValue::Str(bg_hex.to_string()));
    m.insert("height".to_string(), CValue::Num(f64::from(height)));
    m.insert("id".to_string(), CValue::Str(frame_id.to_string()));
    m.insert("layout_path".to_string(), CValue::Str(layout_rel.to_string()));
    m.insert("regions".to_string(), CValue::Arr(regions));
    m.insert("rgba_path".to_string(), CValue::Str(rgba_rel.to_string()));
    m.insert("scale_pct".to_string(), CValue::Num(f64::from(scale_pct)));
    m.insert("theme".to_string(), CValue::Str(theme_id.as_str().to_string()));
    m.insert("width".to_string(), CValue::Num(f64::from(width)));
    Ok(CValue::Obj(m))
}

fn status_pairs_to_cvalue(pairs: &[StatusCvdPairSpec]) -> CValue {
    let arr: Vec<CValue> = pairs
        .iter()
        .map(|p| {
            let mut m = BTreeMap::new();
            m.insert("a_glyph".to_string(), CValue::Str(p.a_glyph.clone()));
            m.insert("a_hex".to_string(), CValue::Str(p.a_hex.clone()));
            m.insert("a_label".to_string(), CValue::Str(p.a_label.clone()));
            m.insert("a_text".to_string(), CValue::Str(p.a_text.clone()));
            m.insert("b_glyph".to_string(), CValue::Str(p.b_glyph.clone()));
            m.insert("b_hex".to_string(), CValue::Str(p.b_hex.clone()));
            m.insert("b_label".to_string(), CValue::Str(p.b_label.clone()));
            m.insert("b_text".to_string(), CValue::Str(p.b_text.clone()));
            m.insert("id".to_string(), CValue::Str(p.id.clone()));
            m.insert("min_delta_e".to_string(), CValue::Num(p.min_delta_e));
            m.insert("theme".to_string(), CValue::Str(p.theme.as_str().to_string()));
            CValue::Obj(m)
        })
        .collect();
    let mut root = BTreeMap::new();
    root.insert("schema".to_string(), CValue::Num(1.0));
    root.insert("status_pairs".to_string(), CValue::Arr(arr));
    CValue::Obj(root)
}

/// Clean-room 8×8 monochrome bitmap glyph table for printable ASCII `0x20..=0x7E` plus fallback.
fn glyph_bitmap_8x8(code: u32) -> [u8; 8] {
    match code {
        0x20 => [0x00; 8],
        0x21 => [0x18, 0x18, 0x18, 0x18, 0x18, 0x00, 0x18, 0x00],
        0x22 => [0x66, 0x66, 0x24, 0x00, 0x00, 0x00, 0x00, 0x00],
        0x23 => [0x24, 0x7E, 0x24, 0x24, 0x7E, 0x24, 0x00, 0x00],
        0x24 => [0x18, 0x3E, 0x58, 0x3C, 0x1A, 0x7C, 0x18, 0x00],
        0x25 => [0x62, 0x64, 0x08, 0x10, 0x26, 0x46, 0x00, 0x00],
        0x26 => [0x38, 0x44, 0x38, 0x4A, 0x44, 0x3A, 0x00, 0x00],
        0x27 => [0x18, 0x18, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00],
        0x28 => [0x0C, 0x18, 0x30, 0x30, 0x30, 0x18, 0x0C, 0x00],
        0x29 => [0x30, 0x18, 0x0C, 0x0C, 0x0C, 0x18, 0x30, 0x00],
        0x2A => [0x00, 0x44, 0x28, 0x7C, 0x28, 0x44, 0x00, 0x00],
        0x2B => [0x00, 0x18, 0x18, 0x7E, 0x18, 0x18, 0x00, 0x00],
        0x2C => [0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x30, 0x00],
        0x2D => [0x00, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x00, 0x00],
        0x2E => [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00],
        0x2F => [0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x00, 0x00],
        0x30 => [0x3C, 0x66, 0x6E, 0x76, 0x66, 0x66, 0x3C, 0x00],
        0x31 => [0x18, 0x38, 0x18, 0x18, 0x18, 0x18, 0x7E, 0x00],
        0x32 => [0x3C, 0x66, 0x06, 0x1C, 0x30, 0x60, 0x7E, 0x00],
        0x33 => [0x3C, 0x66, 0x06, 0x1C, 0x06, 0x66, 0x3C, 0x00],
        0x34 => [0x0C, 0x1C, 0x3C, 0x6C, 0x7E, 0x0C, 0x0C, 0x00],
        0x35 => [0x7E, 0x60, 0x7C, 0x06, 0x06, 0x66, 0x3C, 0x00],
        0x36 => [0x3C, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x3C, 0x00],
        0x37 => [0x7E, 0x06, 0x0C, 0x18, 0x30, 0x30, 0x30, 0x00],
        0x38 => [0x3C, 0x66, 0x66, 0x3C, 0x66, 0x66, 0x3C, 0x00],
        0x39 => [0x3C, 0x66, 0x66, 0x3E, 0x06, 0x0C, 0x38, 0x00],
        0x3A => [0x00, 0x18, 0x18, 0x00, 0x18, 0x18, 0x00, 0x00],
        0x3B => [0x00, 0x18, 0x18, 0x00, 0x18, 0x18, 0x30, 0x00],
        0x3C => [0x06, 0x0C, 0x18, 0x30, 0x18, 0x0C, 0x06, 0x00],
        0x3D => [0x00, 0x00, 0x7E, 0x00, 0x7E, 0x00, 0x00, 0x00],
        0x3E => [0x60, 0x30, 0x18, 0x0C, 0x18, 0x30, 0x60, 0x00],
        0x3F => [0x3C, 0x66, 0x06, 0x1C, 0x18, 0x00, 0x18, 0x00],
        0x40 => [0x3C, 0x66, 0x6E, 0x6A, 0x6E, 0x60, 0x3C, 0x00],
        0x41 => [0x18, 0x3C, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x00],
        0x42 => [0x7C, 0x66, 0x66, 0x7C, 0x66, 0x66, 0x7C, 0x00],
        0x43 => [0x3C, 0x66, 0x60, 0x60, 0x60, 0x66, 0x3C, 0x00],
        0x44 => [0x78, 0x6C, 0x66, 0x66, 0x66, 0x6C, 0x78, 0x00],
        0x45 => [0x7E, 0x60, 0x60, 0x78, 0x60, 0x60, 0x7E, 0x00],
        0x46 => [0x7E, 0x60, 0x60, 0x78, 0x60, 0x60, 0x60, 0x00],
        0x47 => [0x3C, 0x66, 0x60, 0x6E, 0x66, 0x66, 0x3E, 0x00],
        0x48 => [0x66, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x66, 0x00],
        0x49 => [0x3C, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00],
        0x4A => [0x1E, 0x0C, 0x0C, 0x0C, 0x6C, 0x6C, 0x38, 0x00],
        0x4B => [0x66, 0x6C, 0x78, 0x70, 0x78, 0x6C, 0x66, 0x00],
        0x4C => [0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x7E, 0x00],
        0x4D => [0x63, 0x77, 0x7F, 0x6B, 0x63, 0x63, 0x63, 0x00],
        0x4E => [0x66, 0x76, 0x7E, 0x7E, 0x6E, 0x66, 0x66, 0x00],
        0x4F => [0x3C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00],
        0x50 => [0x7C, 0x66, 0x66, 0x7C, 0x60, 0x60, 0x60, 0x00],
        0x51 => [0x3C, 0x66, 0x66, 0x66, 0x6A, 0x6C, 0x36, 0x00],
        0x52 => [0x7C, 0x66, 0x66, 0x7C, 0x6C, 0x66, 0x66, 0x00],
        0x53 => [0x3C, 0x66, 0x60, 0x3C, 0x06, 0x66, 0x3C, 0x00],
        0x54 => [0x7E, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00],
        0x55 => [0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00],
        0x56 => [0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x00],
        0x57 => [0x63, 0x63, 0x63, 0x6B, 0x7F, 0x77, 0x63, 0x00],
        0x58 => [0x66, 0x66, 0x3C, 0x18, 0x3C, 0x66, 0x66, 0x00],
        0x59 => [0x66, 0x66, 0x66, 0x3C, 0x18, 0x18, 0x18, 0x00],
        0x5A => [0x7E, 0x06, 0x0C, 0x18, 0x30, 0x60, 0x7E, 0x00],
        0x5B => [0x3C, 0x30, 0x30, 0x30, 0x30, 0x30, 0x3C, 0x00],
        0x5C => [0x40, 0x20, 0x10, 0x08, 0x04, 0x02, 0x00, 0x00],
        0x5D => [0x3C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x3C, 0x00],
        0x5E => [0x18, 0x3C, 0x66, 0x00, 0x00, 0x00, 0x00, 0x00],
        0x5F => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x7E, 0x00],
        0x60 => [0x30, 0x18, 0x0C, 0x00, 0x00, 0x00, 0x00, 0x00],
        0x61 => [0x00, 0x00, 0x3C, 0x06, 0x3E, 0x66, 0x3E, 0x00],
        0x62 => [0x60, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x7C, 0x00],
        0x63 => [0x00, 0x00, 0x3C, 0x60, 0x60, 0x66, 0x3C, 0x00],
        0x64 => [0x06, 0x06, 0x3E, 0x66, 0x66, 0x66, 0x3E, 0x00],
        0x65 => [0x00, 0x00, 0x3C, 0x66, 0x7E, 0x60, 0x3C, 0x00],
        0x66 => [0x1C, 0x30, 0x7C, 0x30, 0x30, 0x30, 0x30, 0x00],
        0x67 => [0x00, 0x00, 0x3E, 0x66, 0x66, 0x3E, 0x06, 0x3C],
        0x68 => [0x60, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x00],
        0x69 => [0x18, 0x00, 0x38, 0x18, 0x18, 0x18, 0x3C, 0x00],
        0x6A => [0x0C, 0x00, 0x1C, 0x0C, 0x0C, 0x6C, 0x38, 0x00],
        0x6B => [0x60, 0x60, 0x66, 0x6C, 0x78, 0x6C, 0x66, 0x00],
        0x6C => [0x38, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00],
        0x6D => [0x00, 0x00, 0x76, 0x7F, 0x6B, 0x63, 0x63, 0x00],
        0x6E => [0x00, 0x00, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x00],
        0x6F => [0x00, 0x00, 0x3C, 0x66, 0x66, 0x66, 0x3C, 0x00],
        0x70 => [0x00, 0x00, 0x7C, 0x66, 0x66, 0x7C, 0x60, 0x60],
        0x71 => [0x00, 0x00, 0x3E, 0x66, 0x66, 0x3E, 0x06, 0x06],
        0x72 => [0x00, 0x00, 0x7C, 0x66, 0x60, 0x60, 0x60, 0x00],
        0x73 => [0x00, 0x00, 0x3E, 0x60, 0x3C, 0x06, 0x7C, 0x00],
        0x74 => [0x30, 0x30, 0x7C, 0x30, 0x30, 0x36, 0x1C, 0x00],
        0x75 => [0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x3E, 0x00],
        0x76 => [0x00, 0x00, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x00],
        0x77 => [0x00, 0x00, 0x63, 0x63, 0x6B, 0x7F, 0x36, 0x00],
        0x78 => [0x00, 0x00, 0x66, 0x3C, 0x18, 0x3C, 0x66, 0x00],
        0x79 => [0x00, 0x00, 0x66, 0x66, 0x66, 0x3E, 0x06, 0x3C],
        0x7A => [0x00, 0x00, 0x7E, 0x0C, 0x18, 0x30, 0x7E, 0x00],
        0x7B => [0x0E, 0x18, 0x18, 0x70, 0x18, 0x18, 0x0E, 0x00],
        0x7C => [0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00],
        0x7D => [0x70, 0x18, 0x18, 0x0E, 0x18, 0x18, 0x70, 0x00],
        0x7E => [0x32, 0x4C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        _ => [0x7E, 0x42, 0x5A, 0x5A, 0x5A, 0x42, 0x7E, 0x00],
    }
}

fn decimal_prefix_chars(label: &str) -> usize {
    label.chars().position(|ch| ch == '.').unwrap_or_else(|| label.chars().count())
}

// ------------------------------------------------------------------ Multi-State Headless Renderer (VIZ.SHELL.THEME.CHECK)

/// Interaction visual state rendered by [`render_panels_headless`] (`VIZ.SHELL.THEME.CHECK`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WidgetRenderState {
    #[default]
    Normal,
    Hover,
    Focus,
    Disabled,
}

impl WidgetRenderState {
    /// All four rendered interaction states in canonical order.
    pub const ALL: [Self; 4] = [Self::Normal, Self::Hover, Self::Focus, Self::Disabled];

    /// Canonical lowercase wire string (`"normal"`, `"hover"`, `"focus"`, `"disabled"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Hover => "hover",
            Self::Focus => "focus",
            Self::Disabled => "disabled",
        }
    }
}

/// Configuration for deterministic software-adapter multi-state rendering via
/// [`render_panels_headless`] (`VIZ.SHELL.THEME.CHECK`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PanelRenderOptions {
    /// Interaction state applied during rendering.
    pub state: WidgetRenderState,
    /// Explicit widget ID to receive keyboard focus when `state == WidgetRenderState::Focus`.
    /// When `None`, the first enabled keyboard-focusable widget receives focus.
    pub focused_widget: Option<String>,
    /// Global focus-ring suppression switch strictly for `AC-3` (`SC 2.4.7`) negative testing.
    pub suppress_focus_ring: bool,
    /// Per-widget focus-ring suppression set for targeted `AC-3` (`SC 2.4.7`) negative testing.
    pub suppress_focus_widgets: BTreeSet<String>,
    /// Optional explicit `(width_px, height_px)` override per widget ID strictly for `SC 2.5.8`
    /// negative testing of undersized interactive controls without relaxing `PanelUi` clamping.
    pub unclamped_widget_sizes: BTreeMap<String, (f32, f32)>,
    /// Optional explicit `(font_size_px, font_weight)` typography override per widget ID
    /// (e.g. verifying large-text WCAG thresholds).
    pub widget_typography_overrides: BTreeMap<String, (f32, u16)>,
}

/// Rendered geometry, typography, and token-resolved foreground metadata for one widget in a
/// [`HeadlessRenderFrame`] (`VIZ.SHELL.THEME.CHECK`).
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedWidgetMeta {
    pub widget_id: String,
    pub panel_id: String,
    pub role: AxRole,
    pub has_text: bool,
    pub font_size_px: f32,
    pub font_weight: u16,
    pub fg_rgb: [u8; 3],
    pub interactive: bool,
    pub keyboard_focusable: bool,
    /// Rendered pixel rectangle matching the corresponding [`crate::a11y::InspectionNode::bounds`].
    pub bounds: Rect2d,
}

/// Complete software-rendered RGBA8 framebuffer paired with its single-frame [`AxTree`],
/// [`InspectionTree`], and per-widget rendering metadata (`VIZ.SHELL.THEME.CHECK`).
#[derive(Debug, Clone)]
pub struct HeadlessRenderFrame {
    pub theme: ThemeId,
    pub state: WidgetRenderState,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub ax_tree: AxTree,
    pub inspection: InspectionTree,
    pub widgets: BTreeMap<String, RenderedWidgetMeta>,
}

impl HeadlessRenderFrame {
    /// Reads the opaque `[r, g, b]` pixel at `(x, y)`, returning `None` if out of bounds.
    pub fn pixel_rgb(&self, x: u32, y: u32) -> Option<[u8; 3]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let idx = usize::try_from(y)
            .ok()?
            .checked_mul(usize::try_from(self.width).ok()?)?
            .checked_add(usize::try_from(x).ok()?)?
            .checked_mul(4)?;
        let chunk = self.rgba.get(idx..idx.checked_add(3)?)?;
        Some([chunk[0], chunk[1], chunk[2]])
    }
}

struct MeasuredNode {
    width: f64,
    height: f64,
    font_px: f32,
    font_weight: u16,
    display_text: Option<String>,
    table_grid: Option<TableGridMetrics>,
    children: Vec<MeasuredNode>,
}

struct TableGridMetrics {
    col0_w: f64,
    col1_w: f64,
    hdr_h: f64,
    row_hs: Vec<f64>,
    col_header_indices: [usize; 2],
    row_header_indices: Vec<usize>,
    cell_indices: Vec<usize>,
}

struct HeadlessLayoutCtx<'a> {
    tokens: &'a ThemeTokens,
    visuals: ToolkitVisuals,
    scale_ctx: PanelScaleContext,
    opts: &'a PanelRenderOptions,
    eff_scale: f64,
    pad: f64,
    gap: f64,
}

/// Renders every open registered panel in `host` headlessly on the deterministic CPU software
/// adapter using `tokens`, `scale_ctx`, and `opts` (`VIZ.SHELL.THEME.CHECK`).
///
/// Guarantees:
/// - Zero GPU/Vulkan/DX12 hardware dependency (never fails with `NoAdapter`).
/// - Zero literal colors: every fill, border, glyph, viewport preview, hover state, disabled
///   state, and `2 px` focus ring derives strictly from `tokens` / [`to_toolkit_visuals`].
/// - Exact 1:1 parity between rendered RGBA pixel rectangles, [`RenderedWidgetMeta::bounds`],
///   and [`InspectionTree`] node bounds (`AxBounds`).
pub fn render_panels_headless(
    host: &mut DockHost,
    tokens: &ThemeTokens,
    scale_ctx: PanelScaleContext,
    opts: &PanelRenderOptions,
) -> Result<HeadlessRenderFrame, ShellError> {
    render_panels_headless_with_l10n(host, tokens, scale_ctx, CatalogUiText::bundled_english_arc(), opts)
}

/// Renders every open registered panel in `host` headlessly on the deterministic CPU software
/// adapter localized through `ui_text` (`VIZ.SHELL.THEME.CHECK`, `VIZ.SHELL.THEME.L10N`).
pub fn render_panels_headless_with_l10n(
    host: &mut DockHost,
    tokens: &ThemeTokens,
    scale_ctx: PanelScaleContext,
    ui_text: Arc<dyn UiText>,
    opts: &PanelRenderOptions,
) -> Result<HeadlessRenderFrame, ShellError> {
    let mut panel_ids = host.open_panel_ids();
    if panel_ids.is_empty() {
        panel_ids = host.panel_metas().into_iter().map(|m| m.id).collect();
    }
    if panel_ids.is_empty() {
        return Err(ShellError::Data("DockHost has no registered panels to render".to_string()));
    }

    let metas_by_id: BTreeMap<PanelId, PanelMeta> = host.panel_metas().into_iter().map(|m| (m.id.clone(), m)).collect();

    let mut panel_trees: Vec<(PanelId, Option<PanelMeta>, Vec<UiNode>)> = Vec::with_capacity(panel_ids.len());
    for pid in panel_ids {
        let nodes = host.render_panel_with_l10n(&pid, scale_ctx, Arc::clone(&ui_text))?;
        let meta = metas_by_id.get(&pid).cloned();
        panel_trees.push((pid, meta, nodes));
    }

    let eff_scale = scale_ctx.effective_scale.factor();
    let pad = (scale_ctx.space_inset_md_px * eff_scale).round().max(10.0);
    let gap = (scale_ctx.space_gap_sm_px * eff_scale).round().max(8.0);
    let ctx = HeadlessLayoutCtx { tokens, visuals: to_toolkit_visuals(tokens), scale_ctx, opts, eff_scale, pad, gap };

    // Pass 1: measure every panel and child UiNode deterministically.
    let mut measured_panels: Vec<(f64, f64, Vec<MeasuredNode>)> = Vec::with_capacity(panel_trees.len());
    let mut max_panel_w = 320.0_f64;
    for (_, _, nodes) in &panel_trees {
        let mut children_m = Vec::with_capacity(nodes.len());
        let mut inner_w = 0.0_f64;
        let mut inner_h = 0.0_f64;
        for (idx, node) in nodes.iter().enumerate() {
            let m = measure_ui_node(node, &ctx);
            inner_w = inner_w.max(m.width);
            if idx > 0 {
                inner_h += ctx.gap;
            }
            inner_h += m.height;
            children_m.push(m);
        }
        let panel_w = (inner_w + ctx.pad * 2.0).ceil().max(240.0);
        let panel_h = (inner_h + ctx.pad * 2.0).ceil().max(64.0);
        max_panel_w = max_panel_w.max(panel_w);
        measured_panels.push((panel_w, panel_h, children_m));
    }

    let win_w_f = (max_panel_w + ctx.pad * 2.0).ceil();
    let mut total_h_f = ctx.pad;
    for (idx, (_, ph, _)) in measured_panels.iter().enumerate() {
        if idx > 0 {
            total_h_f += ctx.gap;
        }
        total_h_f += *ph;
    }
    total_h_f = (total_h_f + ctx.pad).ceil();

    let (win_w, win_h) = validate_canvas_dims(win_w_f, total_h_f, "headless canvas")?;

    let mut canvas = RgbaCanvas::new(win_w, win_h, tokens.color_of(UiStyleToken::SurfaceBase))?;
    let (_, win_title) = resolve_chrome_message(ui_text.as_ref(), "shell.window.title")?;
    let mut ax = AxTreeBuilder::with_capacity(
        &win_title,
        AxBounds::from_sanitized(0.0, 0.0, f64::from(win_w), f64::from(win_h)),
        64,
    );
    ax.set_root_detail(&format!("theme={} state={}", tokens.id.setting_str(), opts.state.as_str()));
    let root_id = ax.root_id().clone();
    let mut widgets: BTreeMap<String, RenderedWidgetMeta> = BTreeMap::new();

    // Pass 2: paint every panel and UiNode with exact matching AxBounds.
    let empty_args = Args::empty();
    let panel_style =
        tokens.resolve_style(UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised, Some(UiStyleToken::BorderStrong));
    let mut panel_y = ctx.pad;
    for ((panel_id, meta_opt, nodes), (_, panel_h, measured_nodes)) in panel_trees.iter().zip(measured_panels.iter()) {
        let panel_rect = Rect2d { x: ctx.pad, y: panel_y, w: max_panel_w, h: *panel_h };
        canvas.fill_rect(panel_rect, panel_style.bg);
        if let Some(border) = panel_style.border {
            canvas.stroke_rect(panel_rect, border);
        }

        let panel_name = nodes.iter().find(|n| n.role == UiRole::Heading && !n.label.trim().is_empty()).map_or_else(
            || {
                meta_opt.as_ref().map_or_else(
                    || panel_id.as_str().to_string(),
                    |m| ui_text.message(&m.title, &empty_args).into_owned(),
                )
            },
            |n| n.label.clone(),
        );
        let mut pspec = AxNodeSpec::new(panel_id.as_str(), AxRole::Panel, panel_name);
        pspec.bounds = rect_to_ax_bounds(panel_rect);
        pspec.state.detail = Some("open".to_string());
        if let Some(meta) = meta_opt {
            pspec.attrs.message_id = Some(meta.title.clone());
        }
        let panel_ax_id = ax.add_node(&root_id, pspec)?;

        let inner_x = panel_rect.x + ctx.pad;
        let inner_w = (panel_rect.w - ctx.pad * 2.0).max(16.0);
        let mut cursor_y = panel_rect.y + ctx.pad;

        for (node, measured) in nodes.iter().zip(measured_nodes.iter()) {
            let stretch = should_stretch_node(node, opts);
            let node_w = if stretch { inner_w.max(measured.width) } else { measured.width };
            let rect = Rect2d { x: inner_x, y: cursor_y, w: node_w, h: measured.height };
            paint_ui_node(
                &mut canvas,
                &mut ax,
                &mut widgets,
                &panel_ax_id,
                panel_id.as_str(),
                node,
                measured,
                rect,
                &ctx,
            )?;
            cursor_y += measured.height + ctx.gap;
        }

        panel_y += *panel_h + ctx.gap;
    }

    let focused_hint = match (opts.state, &opts.focused_widget) {
        (WidgetRenderState::Focus, Some(raw)) => Some(WidgetId::parse(raw)?),
        _ => None,
    };

    let ax_tree = ax.finish(focused_hint.as_ref(), None)?;
    ax_tree.assert_no_duplicates()?;
    ax_tree.verify_projection_parity()?;

    if opts.state == WidgetRenderState::Focus {
        if let Some(requested) = &opts.focused_widget {
            if ax_tree.get_str(requested).is_none() {
                return Err(ShellError::Data(format!(
                    "focused_widget {requested:?} does not exist in rendered panels"
                )));
            }
        }
        let target_id = opts.focused_widget.as_deref().unwrap_or_else(|| ax_tree.focus_id().as_str());
        let suppressed = opts.suppress_focus_ring || opts.suppress_focus_widgets.contains(target_id);
        if !suppressed {
            if let Some(ax_node) = ax_tree.get_str(target_id) {
                if ax_node.state.enabled && ax_node.state.keyboard_focusable {
                    if let Some(meta) = widgets.get(target_id) {
                        canvas.draw_focus_ring_2px(meta.bounds, tokens.color_of(UiStyleToken::FocusRing));
                    }
                }
            }
        }
    }

    let inspection = ax_tree.to_inspection_tree(InspectionOptions::default());

    Ok(HeadlessRenderFrame {
        theme: tokens.id,
        state: opts.state,
        width: win_w,
        height: win_h,
        rgba: canvas.into_bytes(),
        ax_tree,
        inspection,
        widgets,
    })
}

fn should_stretch_node(node: &UiNode, opts: &PanelRenderOptions) -> bool {
    if opts.unclamped_widget_sizes.contains_key(&node.widget_id) {
        return false;
    }
    matches!(node.role, UiRole::Heading | UiRole::Tree | UiRole::TreeItem | UiRole::Table | UiRole::Row)
        || (node.role == UiRole::Region && !node.children.is_empty())
}

fn resolve_node_typography(
    node: &UiNode,
    tokens: &ThemeTokens,
    eff_scale: f64,
    opts: &PanelRenderOptions,
) -> (f32, u16) {
    if let Some(&(fs, fw)) = opts.widget_typography_overrides.get(&node.widget_id) {
        return (sanitize_font_size(fs), fw);
    }
    let role_key = match node.role {
        UiRole::Heading => "type.heading.3",
        UiRole::Cell => "type.numeric",
        UiRole::ColumnHeader | UiRole::RowHeader | UiRole::Status => "type.label",
        _ => "type.body",
    };
    let tok = tokens
        .type_scale
        .get(role_key)
        .or_else(|| tokens.type_scale.get("type.body"))
        .or_else(|| tokens.type_scale.values().next());
    match tok {
        Some(t) => {
            let scaled = (f64::from(t.font_size_px) * eff_scale).round() as f32;
            (sanitize_font_size(scaled), t.font_weight)
        }
        None => {
            let scaled = (f64::from(DEFAULT_FONT_SIZE_PX) * eff_scale).round() as f32;
            (sanitize_font_size(scaled), 400)
        }
    }
}

fn leaf_display_text(node: &UiNode) -> Option<String> {
    if !node.children.is_empty() || node.is_viewport_slot || matches!(node.role, UiRole::Canvas) {
        return None;
    }
    if node.ax.role_override == Some(AxRole::ValueOfRecord) {
        if let Some(val) = node.ax.value.as_deref().filter(|s| !s.trim().is_empty()) {
            return Some(val.to_string());
        }
    }
    if node.label.trim().is_empty() {
        None
    } else {
        Some(node.label.clone())
    }
}

fn resolve_node_style(
    node: &UiNode,
    tokens: &ThemeTokens,
    visuals: &ToolkitVisuals,
    state: WidgetRenderState,
) -> (PanelStyle, bool) {
    if node.ax.disabled || (state == WidgetRenderState::Disabled && node.interactive) {
        let style = tokens.resolve_style(
            UiStyleToken::TextMuted,
            UiStyleToken::SurfaceRaised,
            Some(UiStyleToken::BorderSubtle),
        );
        return (style, false);
    }
    match state {
        WidgetRenderState::Hover if node.interactive && !node.is_viewport_slot => (visuals.primary_button_hover, true),
        _ => {
            let bg_tok =
                if !node.children.is_empty() && matches!(node.role, UiRole::Tree | UiRole::Table | UiRole::Region) {
                    UiStyleToken::SurfaceBase
                } else {
                    node.bg
                };
            (tokens.resolve_style(node.fg, bg_tok, node.border), true)
        }
    }
}

fn measure_ui_node(node: &UiNode, ctx: &HeadlessLayoutCtx<'_>) -> MeasuredNode {
    let (font_px, font_weight) = resolve_node_typography(node, ctx.tokens, ctx.eff_scale, ctx.opts);
    let display_text = leaf_display_text(node);

    if let Some(&(ow, oh)) = ctx.opts.unclamped_widget_sizes.get(&node.widget_id) {
        let w = if ow.is_finite() { f64::from(ow).max(4.0).round() } else { 16.0 };
        let h = if oh.is_finite() { f64::from(oh).max(4.0).round() } else { 16.0 };
        let children: Vec<MeasuredNode> = node.children.iter().map(|c| measure_ui_node(c, ctx)).collect();
        return MeasuredNode { width: w, height: h, font_px, font_weight, display_text, table_grid: None, children };
    }

    if node.is_viewport_slot || matches!(node.role, UiRole::Canvas) {
        let w = f64::from(node.physical_size.width.max(240)).ceil();
        let h = f64::from(node.physical_size.height.max(160)).ceil();
        return MeasuredNode {
            width: w,
            height: h,
            font_px,
            font_weight,
            display_text: None,
            table_grid: None,
            children: Vec::new(),
        };
    }

    if node.children.is_empty() {
        let adv = f64::from(tabular_advance_px(font_px));
        let glyph_h = f64::from(font_px).round().max(8.0);
        let text_w = display_text.as_deref().map_or(0.0, |t| (t.chars().count() as f64) * adv);
        let mut w = (text_w + 16.0).ceil().max(f64::from(node.physical_size.width)).max(24.0);
        let mut h = (glyph_h + 12.0).ceil().max(f64::from(node.physical_size.height)).max(24.0);
        if node.interactive {
            let min_t = (ctx.scale_ctx.min_target_logical_px * ctx.eff_scale).round();
            w = w.max(min_t);
            h = h.max(min_t);
        }
        return MeasuredNode {
            width: w,
            height: h,
            font_px,
            font_weight,
            display_text,
            table_grid: None,
            children: Vec::new(),
        };
    }

    let children: Vec<MeasuredNode> = node.children.iter().map(|c| measure_ui_node(c, ctx)).collect();

    // Two-column grid layout for declarative tables carrying ColumnHeader + RowHeader + Cell children.
    if node.role == UiRole::Table
        && node.children.iter().all(|c| matches!(c.role, UiRole::ColumnHeader | UiRole::RowHeader | UiRole::Cell))
    {
        let mut col_hdrs = Vec::new();
        let mut row_hdrs = Vec::new();
        let mut cells = Vec::new();
        for (idx, c) in node.children.iter().enumerate() {
            match c.role {
                UiRole::ColumnHeader => col_hdrs.push(idx),
                UiRole::RowHeader => row_hdrs.push(idx),
                UiRole::Cell => cells.push(idx),
                _ => {}
            }
        }
        if col_hdrs.len() == 2 && row_hdrs.len() == cells.len() && !row_hdrs.is_empty() {
            let c0_idx = col_hdrs[0];
            let c1_idx = col_hdrs[1];
            let mut col0_w = children[c0_idx].width;
            let mut col1_w = children[c1_idx].width;
            let hdr_h = children[c0_idx].height.max(children[c1_idx].height);
            let mut row_hs = Vec::with_capacity(row_hdrs.len());
            let mut body_h = hdr_h;
            for (&ri, &ci) in row_hdrs.iter().zip(cells.iter()) {
                col0_w = col0_w.max(children[ri].width);
                col1_w = col1_w.max(children[ci].width);
                let rh = children[ri].height.max(children[ci].height);
                row_hs.push(rh);
                body_h += ctx.gap + rh;
            }
            let w = (ctx.pad + col0_w + ctx.gap + col1_w + ctx.pad).ceil();
            let h = (ctx.pad + body_h + ctx.pad).ceil();
            return MeasuredNode {
                width: w,
                height: h,
                font_px,
                font_weight,
                display_text: None,
                table_grid: Some(TableGridMetrics {
                    col0_w,
                    col1_w,
                    hdr_h,
                    row_hs,
                    col_header_indices: [c0_idx, c1_idx],
                    row_header_indices: row_hdrs,
                    cell_indices: cells,
                }),
                children,
            };
        }
    }

    // General vertical stack for Tree, List, Row, and other containers.
    let mut inner_w = 0.0_f64;
    let mut inner_h = 0.0_f64;
    for (idx, cm) in children.iter().enumerate() {
        inner_w = inner_w.max(cm.width);
        if idx > 0 {
            inner_h += ctx.gap;
        }
        inner_h += cm.height;
    }
    let w = (inner_w + ctx.pad * 2.0).ceil().max(120.0);
    let h = (inner_h + ctx.pad * 2.0).ceil().max(48.0);
    MeasuredNode { width: w, height: h, font_px, font_weight, display_text: None, table_grid: None, children }
}

fn paint_software_viewport_slot(canvas: &mut RgbaCanvas, slot: Rect2d, tokens: &ThemeTokens) {
    let clear = tokens.color_of(UiStyleToken::SurfaceSunken);
    let grid = tokens.color_of(UiStyleToken::BorderSubtle);
    let accent = tokens.color_of(UiStyleToken::BrandAccent);
    let border = tokens.color_of(UiStyleToken::BorderStrong);

    canvas.fill_rect(slot, clear);

    let x0 = clamp_coord(slot.x, canvas.width());
    let y0 = clamp_coord(slot.y, canvas.height());
    let x1 = clamp_coord(slot.x + slot.w, canvas.width());
    let y1 = clamp_coord(slot.y + slot.h, canvas.height());
    let w = x1.saturating_sub(x0);
    let h = y1.saturating_sub(y0);
    if w > 0 && h > 0 {
        let stride = canvas.width() as usize;
        let grid_rgb = grid.to_array();
        let accent_rgb = accent.to_array();
        let step = 32usize;
        for dy in (0..h).step_by(step) {
            for dx in 0..w {
                canvas.put_px(stride, x0 + dx, y0 + dy, grid_rgb);
            }
        }
        for dx in (0..w).step_by(step) {
            for dy in 0..h {
                canvas.put_px(stride, x0 + dx, y0 + dy, grid_rgb);
            }
        }
        let cx = (w / 2) as i64;
        let cy = (h / 2) as i64;
        let radius = (cx.min(cy) * 2 / 3).max(8);
        let r_outer = radius.saturating_mul(radius);
        let inner_r = radius.saturating_mul(6) / 10;
        let r_inner = inner_r.saturating_mul(inner_r);
        for dy in 0..h {
            let oy = (dy as i64).saturating_sub(cy);
            let oy2 = oy.saturating_mul(oy);
            for dx in 0..w {
                let ox = (dx as i64).saturating_sub(cx);
                let d2 = ox.saturating_mul(ox).saturating_add(oy2);
                if d2 <= r_outer && d2 >= r_inner {
                    canvas.put_px(stride, x0 + dx, y0 + dy, accent_rgb);
                }
            }
        }
    }

    canvas.stroke_rect(slot, border);
}

#[allow(clippy::too_many_arguments)]
fn paint_ui_node(
    canvas: &mut RgbaCanvas,
    ax: &mut AxTreeBuilder,
    widgets: &mut BTreeMap<String, RenderedWidgetMeta>,
    parent_ax_id: &WidgetId,
    panel_id: &str,
    node: &UiNode,
    measured: &MeasuredNode,
    rect: Rect2d,
    ctx: &HeadlessLayoutCtx<'_>,
) -> Result<(), ShellError> {
    let (style, enabled) = resolve_node_style(node, ctx.tokens, &ctx.visuals, ctx.opts.state);
    let role = node.ax.role_override.unwrap_or_else(|| AxRole::from_ui_role(node.role));

    if let Some(image) = &node.viewport_image {
        let [w, h] = image.size();
        canvas.blit_rgba(rect, image.pixels().as_flattened(), w, h);
    } else if node.is_viewport_slot || matches!(node.role, UiRole::Canvas) {
        paint_software_viewport_slot(canvas, rect, ctx.tokens);
    } else {
        canvas.fill_rect(rect, style.bg);
        if let Some(border) = style.border {
            canvas.stroke_rect(rect, border);
        }
        if let Some(text) = &measured.display_text {
            let glyph_h = f64::from(measured.font_px).round().max(8.0);
            let adv = f64::from(tabular_advance_px(measured.font_px));
            let text_w = (text.chars().count() as f64) * adv;
            let tx = if rect.w >= text_w + 16.0 { rect.x + 8.0 } else { rect.x + 3.0 };
            let ty = rect.y + ((rect.h - glyph_h) / 2.0).floor().max(2.0);
            let clip =
                Rect2d { x: rect.x + 2.0, y: rect.y + 2.0, w: (rect.w - 4.0).max(0.0), h: (rect.h - 4.0).max(0.0) };
            let _ = canvas.draw_text_clipped(tx, ty, text, measured.font_px, style.fg, clip);
        }
    }

    let mut spec = AxNodeSpec::new(node.widget_id.clone(), role, node.label.clone());
    spec.bounds = rect_to_ax_bounds(rect);
    spec.value = node.ax.value.clone();
    spec.state.enabled = enabled;
    spec.state.interactive = node.interactive;
    spec.state.keyboard_focusable = node.keyboard_focusable && enabled;
    spec.state.selected = node.ax.selected;
    spec.state.expanded = node.ax.expanded;
    spec.state.checked = node.ax.checked;
    spec.state.read_only = node.ax.read_only || matches!(role, AxRole::ValueOfRecord);
    spec.state.hidden = node.ax.hidden;
    spec.state.busy = node.ax.busy;
    spec.state.required = node.ax.required;
    spec.state.modal = node.ax.modal;
    spec.state.live = node.ax.live;
    if !node.state_summary.trim().is_empty() {
        spec.state.detail = Some(node.state_summary.clone());
    }
    spec.actions = node.ax.actions.clone();
    spec.attrs.command = node.ax.command.clone();
    spec.attrs.reason_code = node.ax.reason_code.clone();
    spec.attrs.standards_ref = node.ax.standards_ref.clone();
    spec.attrs.basis = node.ax.basis;
    spec.attrs.entity_id = node.ax.entity_id.clone();
    spec.attrs.message_id = node.ax.message_id.clone();
    spec.attrs.secret = node.ax.secret;
    spec.attrs.description = node.ax.description.clone();
    spec.attrs.position = node.ax.position.clone();

    let node_ax_id = ax.add_node(parent_ax_id, spec)?;

    widgets.insert(
        node_ax_id.as_str().to_string(),
        RenderedWidgetMeta {
            widget_id: node_ax_id.as_str().to_string(),
            panel_id: panel_id.to_string(),
            role,
            has_text: measured.display_text.is_some(),
            font_size_px: measured.font_px,
            font_weight: measured.font_weight,
            fg_rgb: style.fg.to_array(),
            interactive: node.interactive,
            keyboard_focusable: node.keyboard_focusable && enabled,
            bounds: rect,
        },
    );

    if let Some(grid) = &measured.table_grid {
        let extra = (rect.w - (ctx.pad * 2.0 + grid.col0_w + ctx.gap + grid.col1_w)).max(0.0);
        let col0_w = (grid.col0_w + (extra / 2.0).floor()).ceil();
        let col1_w = (grid.col1_w + (extra - (extra / 2.0).floor())).ceil();
        let col0_x = rect.x + ctx.pad;
        let col1_x = col0_x + col0_w + ctx.gap;
        let hdr_y = rect.y + ctx.pad;

        let [c0_idx, c1_idx] = grid.col_header_indices;
        paint_ui_node(
            canvas,
            ax,
            widgets,
            &node_ax_id,
            panel_id,
            &node.children[c0_idx],
            &measured.children[c0_idx],
            Rect2d { x: col0_x, y: hdr_y, w: col0_w, h: grid.hdr_h },
            ctx,
        )?;
        paint_ui_node(
            canvas,
            ax,
            widgets,
            &node_ax_id,
            panel_id,
            &node.children[c1_idx],
            &measured.children[c1_idx],
            Rect2d { x: col1_x, y: hdr_y, w: col1_w, h: grid.hdr_h },
            ctx,
        )?;

        let mut ry = hdr_y + grid.hdr_h + ctx.gap;
        for ((&ri, &ci), &rh) in grid.row_header_indices.iter().zip(grid.cell_indices.iter()).zip(grid.row_hs.iter()) {
            paint_ui_node(
                canvas,
                ax,
                widgets,
                &node_ax_id,
                panel_id,
                &node.children[ri],
                &measured.children[ri],
                Rect2d { x: col0_x, y: ry, w: col0_w, h: rh },
                ctx,
            )?;
            paint_ui_node(
                canvas,
                ax,
                widgets,
                &node_ax_id,
                panel_id,
                &node.children[ci],
                &measured.children[ci],
                Rect2d { x: col1_x, y: ry, w: col1_w, h: rh },
                ctx,
            )?;
            ry += rh + ctx.gap;
        }
    } else if !node.children.is_empty() {
        let child_x = rect.x + ctx.pad;
        let inner_w = (rect.w - ctx.pad * 2.0).max(16.0);
        let mut cy = rect.y + ctx.pad;
        for (child, cm) in node.children.iter().zip(measured.children.iter()) {
            let cw = if should_stretch_node(child, ctx.opts) { inner_w.max(cm.width) } else { cm.width };
            let cr = Rect2d { x: child_x, y: cy, w: cw, h: cm.height };
            paint_ui_node(canvas, ax, widgets, &node_ax_id, panel_id, child, cm, cr, ctx)?;
            cy += cm.height + ctx.gap;
        }
    }

    Ok(())
}

/// Whether a style token is a status-label colour (`sem.status.*`), held to the status APCA floor
/// (D-061) rather than the body-text floor.
const fn is_status_token(tok: UiStyleToken) -> bool {
    matches!(
        tok,
        UiStyleToken::StatusConforms
            | UiStyleToken::StatusIndeterminate
            | UiStyleToken::StatusNonconforms
            | UiStyleToken::StatusNotDecidable
            | UiStyleToken::StatusNotEvaluated
            | UiStyleToken::StatusStale
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_colors() -> Result<(Rgb8, Rgb8), ShellError> {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| ShellError::Io("repo root".into()))?;
        let bundle = TokenBundle::load_from_dir(&repo_root.join("design/tokens"))?;
        let light = bundle.theme(ThemeId::Light)?;
        Ok((light.surface_base, light.text_primary))
    }

    #[test]
    fn draw_text_handles_extreme_coords_and_font_sizes_without_panic_or_hang() -> Result<(), ShellError> {
        let (bg, fg) = test_colors()?;
        let mut canvas = RgbaCanvas::new(128, 64, bg)?;

        let r_max_x = canvas.draw_text(f64::MAX, 0.0, "A", 14.0, fg);
        assert_eq!(r_max_x.h, 14.0);

        let r_inf_y = canvas.draw_text(0.0, f64::INFINITY, "A", 14.0, fg);
        assert_eq!(r_inf_y, Rect2d { x: 0.0, y: 0.0, w: 0.0, h: 0.0 });

        let r_nan_x = canvas.draw_text(f64::NAN, 10.0, "A", 14.0, fg);
        assert_eq!(r_nan_x, Rect2d { x: 0.0, y: 0.0, w: 0.0, h: 0.0 });

        let r_inf_font = canvas.draw_text(4.0, 4.0, "A", f32::INFINITY, fg);
        assert_eq!(r_inf_font.h, f64::from(DEFAULT_FONT_SIZE_PX));

        let r_max_font = canvas.draw_text(4.0, 4.0, "A", f32::MAX, fg);
        assert_eq!(r_max_font.h, f64::from(MAX_FONT_SIZE_PX));

        let r_nan_font = canvas.draw_text(4.0, 4.0, "A", f32::NAN, fg);
        assert_eq!(r_nan_font.h, f64::from(DEFAULT_FONT_SIZE_PX));

        let r_neg = canvas.draw_text(-50.0, 8.0, "HELLO WORLD 12345", 14.0, fg);
        assert_eq!(r_neg.x, -50.0);
        assert_eq!(r_neg.h, 14.0);

        // Verify empty 0x0 canvas and blit_rgba remain non-panicking.
        let mut empty = RgbaCanvas::new(0, 0, bg)?;
        let _ = empty.draw_text(0.0, 0.0, "A", 14.0, fg);
        empty.blit_rgba(Rect2d { x: 0.0, y: 0.0, w: 10.0, h: 10.0 }, &[0u8; 16], 2, 2);
        Ok(())
    }

    #[test]
    fn unicode_decimal_prefix_chars_aligns_minus_and_plus_minus_prefixes() -> Result<(), ShellError> {
        let (bg, fg) = test_colors()?;
        assert_eq!(decimal_prefix_chars("12.0000"), 2);
        assert_eq!(decimal_prefix_chars("0.0500"), 1);
        assert_eq!(decimal_prefix_chars("-0.0120"), 2);
        assert_eq!(decimal_prefix_chars("−0.0120"), 2);
        assert_eq!(decimal_prefix_chars("±0.0500"), 2);
        assert_eq!(decimal_prefix_chars("Ø12.0000"), 3);
        assert_eq!(decimal_prefix_chars("−42"), 3);

        // Verify actual rendered decimal-point column X matches across ASCII and Unicode prefixes.
        let font_px = 14.0_f32;
        let adv = f64::from(tabular_advance_px(font_px));
        let labels = ["12.0000", "−0.0120", "±0.0500"];
        let max_int_chars = labels.iter().map(|s| decimal_prefix_chars(s)).max().unwrap_or(2);
        let decimal_x = 16.0 + (max_int_chars as f64) * adv;

        let mut dot_pixel_xs = Vec::new();
        for label in labels {
            let mut canvas = RgbaCanvas::new(200, 32, bg)?;
            let dot_idx = decimal_prefix_chars(label);
            let aligned_tx = decimal_x - (dot_idx as f64) * adv;
            let _ = canvas.draw_text(aligned_tx, 6.0, label, font_px, fg);

            // Inspect the glyph cell at `decimal_x` where `.` (rows 5..=6 in 8x8 bitmap) lands.
            let cell_x0 = decimal_x.round() as usize;
            let cell_x1 = cell_x0 + (adv.round() as usize);
            let mut first_fg_x = None;
            for x in cell_x0..cell_x1 {
                for y in 6..20 {
                    let idx = (y * 200 + x) * 4;
                    if canvas.as_bytes()[idx..idx + 3] == fg.to_array() {
                        first_fg_x = Some(x);
                        break;
                    }
                }
                if first_fg_x.is_some() {
                    break;
                }
            }
            assert!(first_fg_x.is_some(), "expected rendered '.' glyph pixels for {label:?}");
            dot_pixel_xs.push(first_fg_x);
        }
        assert_eq!(dot_pixel_xs[0], dot_pixel_xs[1]);
        assert_eq!(dot_pixel_xs[0], dot_pixel_xs[2]);
        Ok(())
    }

    #[test]
    fn rgba_canvas_and_validate_canvas_dims_reject_oversize_and_non_finite_dimensions() -> Result<(), ShellError> {
        let (bg, _) = test_colors()?;
        let max_dim = crate::viewport::MAX_VIEWPORT_DIM;

        // RgbaCanvas::new must reject oversize dims/pixels without allocating.
        for (w, h) in [
            (max_dim + 1, 1),
            (1, max_dim + 1),
            (max_dim + 1, 0),
            (0, max_dim + 1),
            (4096, 4097),
            (4097, 4096),
            (max_dim, max_dim),
            (u32::MAX, u32::MAX),
        ] {
            let err = match RgbaCanvas::new(w, h, bg) {
                Err(ShellError::Data(msg)) => msg,
                Err(other) => {
                    return Err(ShellError::Data(format!("expected ShellError::Data for {w}x{h}, got {other:?}")));
                }
                Ok(_) => return Err(ShellError::Data(format!("expected RgbaCanvas::new({w}, {h}) to fail"))),
            };
            assert!(err.contains("exceeds viewport limits"), "unexpected error for {w}x{h}: {err}");
        }

        // Exact single-axis boundary (MAX_VIEWPORT_DIM x 1 = 16,384 px <= MAX_VIEWPORT_PIXELS) succeeds.
        let strip = RgbaCanvas::new(max_dim, 1, bg)?;
        assert_eq!(strip.width(), max_dim);
        assert_eq!(strip.height(), 1);
        assert_eq!(strip.as_bytes().len(), (max_dim as usize) * 4);

        // validate_canvas_dims rejects non-finite, non-positive, fractional overflow, and pixel-cap breaches.
        for (wf, hf) in [
            (f64::NAN, 100.0),
            (100.0, f64::NAN),
            (f64::INFINITY, 100.0),
            (100.0, f64::NEG_INFINITY),
            (0.0, 100.0),
            (100.0, 0.0),
            (0.5, 100.0),
            (-1.0, 100.0),
            (f64::from(max_dim) + 0.5, 1.0),
            (f64::from(max_dim) + 1.0, 1.0),
            (1.0, f64::from(max_dim) + 1.0),
            (1.0e30, 100.0),
            (8192.0, 4096.0),
            (4097.0, 4097.0),
        ] {
            assert!(
                matches!(validate_canvas_dims(wf, hf, "test canvas"), Err(ShellError::Data(_))),
                "expected validate_canvas_dims({wf}, {hf}) to fail closed"
            );
        }

        assert_eq!(validate_canvas_dims(1280.0, 720.0, "test canvas")?, (1280, 720));
        assert_eq!(validate_canvas_dims(4096.0, 4096.0, "test canvas")?, (4096, 4096));
        assert_eq!(validate_canvas_dims(f64::from(max_dim), 1.0, "test canvas")?, (max_dim, 1));
        Ok(())
    }

    #[test]
    fn compute_shell_frame_layout_rejects_oversize_hostile_labels() -> Result<(), ShellError> {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| ShellError::Io("repo root".into()))?;
        let bundle = TokenBundle::load_from_dir(&repo_root.join("design/tokens"))?;
        let light = bundle.theme(ThemeId::Light)?;
        let scale_ctx = PanelScaleContext::from_tokens(
            light,
            EffectiveScale::new(OsScaleFactor::ONE, UiScale::PCT_75),
            MotionPolicy::STANDARD,
        );

        let mut host = DockHost::new(1);
        host.register_demo_panels()?;
        let tree_id = PanelId::parse(DEMO_PANEL_TREE)?;
        let viewport_id = PanelId::parse(DEMO_PANEL_VIEWPORT)?;
        let results_id = PanelId::parse(DEMO_PANEL_RESULTS)?;

        let audit_bar = StatusBar::sample_audit_bar();
        let payload = format!("{}{{count}}", "{".repeat(65_536));
        for hostile_key in
            ["panel.viz.tree.title", "shell.toolbar.save", "shell.status_bar.title", "shell.status_bar.kernel"]
        {
            let mut catalogs = crate::theme::l10n::CatalogSet::load_dir(&repo_root.join("fixtures/viz/l10n"))?;
            let json = format!(
                r#"{{"format":"fid-i18n-catalog@1","version":1,"locale":"en","messages":{{"{hostile_key}":"{payload}"}}}}"#
            );
            let hostile_cat = crate::theme::l10n::Catalog::parse_json(json.as_bytes(), "hostile-en")?;
            catalogs.insert(hostile_cat);
            let ui_text: Arc<dyn UiText> = Arc::new(CatalogUiText::new(
                Arc::new(catalogs),
                crate::theme::l10n::LanguageTag::english(),
                crate::theme::l10n::ScriptFontTable::bundled(),
            ));

            let tree_nodes = host.render_panel_with_l10n(&tree_id, scale_ctx, Arc::clone(&ui_text))?;
            let viewport_nodes = host.render_panel_with_l10n(&viewport_id, scale_ctx, Arc::clone(&ui_text))?;
            let results_nodes = host.render_panel_with_l10n(&results_id, scale_ctx, Arc::clone(&ui_text))?;
            let status_bar_nodes = audit_bar.render_chrome_nodes(scale_ctx, Arc::clone(&ui_text))?;
            let chrome = ShellChromeMessages::resolve(ui_text.as_ref())?;
            let views = extract_panel_views(&chrome, &tree_nodes, &viewport_nodes, &results_nodes);

            let res = compute_shell_frame_layout(light, scale_ctx, &chrome, &views, &status_bar_nodes);
            match res {
                Err(ShellError::Data(msg)) => {
                    assert!(
                        msg.contains("exceeds viewport limits"),
                        "hostile key {hostile_key} returned unexpected error: {msg}"
                    );
                }
                Err(other) => {
                    return Err(ShellError::Data(format!("expected Data error for {hostile_key}, got {other:?}")));
                }
                Ok(layout) => {
                    return Err(ShellError::Data(format!(
                        "expected hostile key {hostile_key} to fail closed, got {}x{}",
                        layout.win_w, layout.win_h
                    )));
                }
            }
        }
        Ok(())
    }
}
