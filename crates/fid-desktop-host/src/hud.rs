//! Championship Native Desktop HUD (`D-073` Wave 3):
//! - 4-theme token table synced 1:1 with `site/style-tokens.json` (`Dark`, `Light`, `Hc`, `Floor`).
//! - Embedded 100% verified Geist Sans + Geist Mono A8 glyph atlas (`assets/geist-atlas.bin`,
//!   SIL OFL 1.1, native 1× and 2× HiDPI faces, zero OS font fallback, zero `unsafe`).
//! - Native anti-aliased vector CVD indicators (`▲ ◆ ● ▼`), 4-corner fiducial logo, Go/No-Go
//!   tolerance gauge, top-right signed color scale, 3D projected corner-bracket reticle +
//!   defect-avoiding callout pin, per-file Confirm Units card, view preset pills, and slim bottom
//!   brand + fresh live readout bar.
//! - Every paint derives HUD copy fresh from state and emits exact clickable [`HudHitbox`]
//!   rectangles (`>= 32 lp` normal, `>= 48 lp` Floor mode) plus `occupied` rects for picking masks.

#![forbid(unsafe_code)]

use crate::compare::{
    classify_deviation, is_clipped_by_planes, signed_dev_srgb, tol_um_to_m, CompareStage, ComparisonSummary, DevZone,
    ScanComparison, VerdictKind,
};
use crate::viewport::ViewPreset;
use fid_geo_frame::LengthUnit;
use fid_shell::ThemeId;
use fid_view_state::state::{Projection, ViewState};
use std::sync::OnceLock;

const GEIST_ATLAS_BYTES: &[u8] = include_bytes!("../assets/geist-atlas.bin");

/// Exact 18-token Championship color palette synced 1:1 with `site/style-tokens.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChampionshipTokens {
    pub paper: [u8; 4],
    pub sheet: [u8; 4],
    pub elevated: [u8; 4],
    pub viewport: [u8; 4],
    pub rule: [u8; 4],
    pub grid: [u8; 4],
    pub ink: [u8; 4],
    pub ink_2: [u8; 4],
    pub accent: [u8; 4],
    pub on_accent: [u8; 4],
    pub ok: [u8; 4],
    pub ok_soft: [u8; 4],
    pub ruby: [u8; 4],
    pub ruby_soft: [u8; 4],
    pub warn: [u8; 4],
    pub warn_soft: [u8; 4],
    pub steel: [u8; 4],
    pub steel_soft: [u8; 4],
}

const fn rgb(r: u8, g: u8, b: u8) -> [u8; 4] {
    [r, g, b, 255]
}

/// Returns the exact Championship theme tokens matching `site/style-tokens.json`.
pub const fn championship_tokens(theme: ThemeId) -> ChampionshipTokens {
    match theme {
        ThemeId::Dark => ChampionshipTokens {
            paper: rgb(0x0b, 0x0e, 0x12),
            sheet: rgb(0x12, 0x17, 0x1e),
            elevated: rgb(0x1b, 0x22, 0x2b),
            viewport: rgb(0x0e, 0x14, 0x1b),
            rule: rgb(0x2b, 0x34, 0x3e),
            grid: rgb(0x1e, 0x25, 0x2e),
            ink: rgb(0xf5, 0xf7, 0xfa),
            ink_2: rgb(0xb0, 0xbb, 0xc8),
            accent: rgb(0xbe, 0xfa, 0x65),
            on_accent: rgb(0x10, 0x18, 0x07),
            ok: rgb(0x64, 0xe6, 0xb0),
            ok_soft: rgb(0x10, 0x2c, 0x26),
            ruby: rgb(0xff, 0x89, 0x97),
            ruby_soft: rgb(0x33, 0x1b, 0x25),
            warn: rgb(0xff, 0xce, 0x76),
            warn_soft: rgb(0x32, 0x27, 0x16),
            steel: rgb(0x88, 0xc8, 0xff),
            steel_soft: rgb(0x14, 0x27, 0x3a),
        },
        ThemeId::Light => ChampionshipTokens {
            paper: rgb(0xf5, 0xf7, 0xfa),
            sheet: rgb(0xff, 0xff, 0xff),
            elevated: rgb(0xee, 0xf2, 0xf6),
            viewport: rgb(0xe9, 0xee, 0xf3),
            rule: rgb(0xd5, 0xdb, 0xe2),
            grid: rgb(0xe7, 0xec, 0xf2),
            ink: rgb(0x11, 0x17, 0x1d),
            ink_2: rgb(0x46, 0x53, 0x63),
            accent: rgb(0x38, 0x63, 0x00),
            on_accent: rgb(0xff, 0xff, 0xff),
            ok: rgb(0x09, 0x62, 0x45),
            ok_soft: rgb(0xe3, 0xf6, 0xee),
            ruby: rgb(0xa4, 0x19, 0x35),
            ruby_soft: rgb(0xff, 0xea, 0xed),
            warn: rgb(0x7e, 0x48, 0x00),
            warn_soft: rgb(0xfe, 0xf1, 0xda),
            steel: rgb(0x16, 0x56, 0x8b),
            steel_soft: rgb(0xe6, 0xf1, 0xff),
        },
        ThemeId::Hc => ChampionshipTokens {
            paper: rgb(0x00, 0x00, 0x00),
            sheet: rgb(0x00, 0x00, 0x00),
            elevated: rgb(0x0e, 0x0e, 0x0e),
            viewport: rgb(0x00, 0x00, 0x00),
            rule: rgb(0xff, 0xff, 0xff),
            grid: rgb(0x15, 0x15, 0x15),
            ink: rgb(0xff, 0xff, 0xff),
            ink_2: rgb(0xf3, 0xf6, 0xff),
            accent: rgb(0xd3, 0xff, 0x68),
            on_accent: rgb(0x00, 0x00, 0x00),
            ok: rgb(0x7b, 0xff, 0xc0),
            ok_soft: rgb(0x00, 0x1e, 0x0d),
            ruby: rgb(0xff, 0x97, 0xa8),
            ruby_soft: rgb(0x25, 0x01, 0x0c),
            warn: rgb(0xff, 0xda, 0x75),
            warn_soft: rgb(0x24, 0x18, 0x00),
            steel: rgb(0x8f, 0xd8, 0xff),
            steel_soft: rgb(0x00, 0x14, 0x2a),
        },
        ThemeId::Floor => ChampionshipTokens {
            paper: rgb(0xff, 0xff, 0xff),
            sheet: rgb(0xf7, 0xf9, 0xfc),
            elevated: rgb(0xed, 0xf1, 0xf6),
            viewport: rgb(0xf4, 0xf7, 0xfa),
            rule: rgb(0x25, 0x33, 0x40),
            grid: rgb(0xe4, 0xea, 0xf0),
            ink: rgb(0x03, 0x09, 0x11),
            ink_2: rgb(0x1c, 0x2a, 0x38),
            accent: rgb(0x28, 0x44, 0x00),
            on_accent: rgb(0xff, 0xff, 0xff),
            ok: rgb(0x00, 0x43, 0x29),
            ok_soft: rgb(0xe0, 0xf7, 0xee),
            ruby: rgb(0x85, 0x05, 0x1f),
            ruby_soft: rgb(0xff, 0xea, 0xed),
            warn: rgb(0x63, 0x2e, 0x00),
            warn_soft: rgb(0xff, 0xf3, 0xdc),
            steel: rgb(0x00, 0x38, 0x66),
            steel_soft: rgb(0xe5, 0xf1, 0xff),
        },
    }
}

/// Interactive HUD button action emitted on hitbox clicks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HudClickAction {
    FocusWorst,
    NextDefect,
    SetStage(CompareStage),
    StepTolerance(i32),
    Preset(ViewPreset),
    ResetView,
    CycleTheme,
    ToggleHelp,
    CaptureScreenshot,
    ExportShareHtml,
    RunInspection,
    SetPendingCadUnit(LengthUnit),
    SetPendingScanUnit(LengthUnit),
    SwapPendingRoles,
    ConfirmPendingCompare,
    ConfirmPartialScan,
    CancelPending,
}

/// Axis-aligned rectangle in physical framebuffer pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub const fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }

    pub const fn intersects(&self, other: &Rect) -> bool {
        self.x < other.x + other.w
            && self.x + self.w > other.x
            && self.y < other.y + other.h
            && self.y + self.h > other.y
    }
}

/// One clickable HUD button hitbox rebuilt freshly on every HUD paint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HudHitbox {
    pub rect: Rect,
    pub action: HudClickAction,
    pub label: String,
}

/// Result of one HUD paint pass: clickable button hitboxes plus occupied panel rectangles.
#[derive(Debug, Clone, Default)]
pub struct HudPaintOutput {
    pub hitboxes: Vec<HudHitbox>,
    pub occupied: Vec<Rect>,
}

/// Pending 2-file unit confirmation view model passed to the HUD painter.
#[derive(Debug, Clone)]
pub struct PendingUnitsView {
    pub cad_label: String,
    pub scan_label: String,
    pub cad_dims_mm: [f64; 3],
    pub scan_dims_mm: [f64; 3],
    pub cad_declared: Option<LengthUnit>,
    pub scan_declared: Option<LengthUnit>,
    pub cad_unit: LengthUnit,
    pub scan_unit: LengthUnit,
    /// True only when selected units produce a scan span >10× smaller than the CAD span,
    /// enabling an explicit secondary `Partial Scan` opt-in while normal `Compare` fails closed.
    pub partial_scale_offered: bool,
}

/// Read-only HUD render inputs derived fresh from live `WindowSessionState`.
pub struct HudRenderInput<'a> {
    pub theme: ThemeId,
    pub scale_factor: f64,
    pub width: u32,
    pub height: u32,
    pub view: &'a ViewState,
    pub backend_label: &'a str,
    pub elapsed_ms: f64,
    pub part_title: &'a str,
    pub part_meta: &'a str,
    pub comparison: Option<(&'a ScanComparison, &'a ComparisonSummary)>,
    pub focused_point_idx: Option<usize>,
    pub hovered_point_idx: Option<usize>,
    pub defect_cursor: usize,
    pub pending_units: Option<&'a PendingUnitsView>,
    pub working_label: Option<&'a str>,
    pub status_hint: &'a str,
    pub toast_text: Option<&'a str>,
    pub error_banner: Option<&'a str>,
    pub show_help: bool,
    pub single_inspect_summary: Option<(&'a str, &'a str, bool)>,
    pub cursor_px: Option<(i32, i32)>,
}

/// Projects a 3D world point (SI metres) onto viewport screen pixels `(sx, sy, depth_m)`
/// matching `OrbitCamera::to_view_state`. Returns `None` if behind the camera near plane.
pub fn project_point_3d(pt_m: [f64; 3], view: &ViewState, width: u32, height: u32) -> Option<(f64, f64, f64)> {
    let eye = view.camera.eye_m;
    let tgt = view.camera.target_m;
    let up = view.camera.up;
    let fwd = norm3([tgt[0] - eye[0], tgt[1] - eye[1], tgt[2] - eye[2]])?;
    let right = norm3(cross3(fwd, up))?;
    let cam_up = cross3(right, fwd);
    let d = [pt_m[0] - eye[0], pt_m[1] - eye[1], pt_m[2] - eye[2]];
    let z = dot3(fwd, d);
    if !z.is_finite() || z <= view.camera.near_m.max(1e-5) {
        return None;
    }
    let fov_y = match view.camera.projection {
        Projection::Perspective { fov_y_rad } => fov_y_rad,
        Projection::Ortho { .. } => 42.0_f64.to_radians(),
    };
    let tan_half = (0.5 * fov_y).tan().max(1e-6);
    let scale = (0.5 * f64::from(height)) / tan_half;
    let sx = 0.5 * f64::from(width) + (dot3(right, d) * scale) / z;
    let sy = 0.5 * f64::from(height) - (dot3(cam_up, d) * scale) / z;
    if sx.is_finite() && sy.is_finite() {
        Some((sx, sy, z))
    } else {
        None
    }
}

/// Picks the closest visible, unoccluded, unclipped comparison point within `max_px` of `(mx, my)`
/// using the exact lifted display coordinates (`cmp.display_point_m`) and deterministic depth/severity
/// priority (ZERO 3D GPU passes).
#[allow(clippy::too_many_arguments)]
pub fn pick_compare_point(
    cmp: &ScanComparison,
    stage: CompareStage,
    tol_um: f64,
    view: &ViewState,
    width: u32,
    height: u32,
    mx: f64,
    my: f64,
    max_px: f64,
) -> Option<usize> {
    let max_r2 = max_px * max_px;
    let eye = view.camera.eye_m;
    let mut best: Option<(usize, f64, bool, f64, f64)> = None;

    for (i, pt) in cmp.points.iter().enumerate() {
        let pos = cmp.display_point_m(i, stage);

        // 1. Respect active section clip planes (matching `fid-render-oracle` exact sign convention).
        if is_clipped_by_planes(pos, &view.clips) {
            continue;
        }

        let Some((sx, sy, depth)) = project_point_3d(pos, view, width, height) else {
            continue;
        };
        let d2 = (sx - mx) * (sx - mx) + (sy - my) * (sy - my);
        if d2 > max_r2 {
            continue;
        }

        // 2. Reject back-facing points on solid CAD faces in After stage, plus O(log N) BVH ray-triangle occlusion.
        let to_eye = [eye[0] - pos[0], eye[1] - pos[1], eye[2] - pos[2]];
        let to_eye_len = (to_eye[0] * to_eye[0] + to_eye[1] * to_eye[1] + to_eye[2] * to_eye[2]).sqrt();
        if !to_eye_len.is_finite() || to_eye_len <= 1e-9 {
            continue;
        }
        if stage == CompareStage::After {
            let cos_facing = (to_eye[0] * pt.surface_normal[0]
                + to_eye[1] * pt.surface_normal[1]
                + to_eye[2] * pt.surface_normal[2])
                / to_eye_len;
            if cos_facing < -0.05 {
                continue;
            }
        }
        let ray_dir = [(pos[0] - eye[0]) / to_eye_len, (pos[1] - eye[1]) / to_eye_len, (pos[2] - eye[2]) / to_eye_len];
        if cmp.ray_occluded(eye, ray_dir, to_eye_len, &view.clips) {
            continue;
        }

        let dev_opt = match stage {
            CompareStage::Before => pt.before_dev_m,
            CompareStage::After => pt.after_dev_m,
        };
        let (is_out, abs_dev) = match dev_opt {
            Some(v) => (matches!(classify_deviation(v, tol_um), DevZone::Over | DevZone::Under), v.abs()),
            None => (false, 0.0),
        };
        let better = match best {
            None => true,
            Some((_, best_d2, best_out, best_abs, best_depth)) => {
                // Depth first when cleanly separated in Z; within same visible surface prefer out-of-tol & cursor proximity.
                let cur_direct = d2 <= (max_px * 0.45).powi(2);
                let prev_direct = best_d2 <= (max_px * 0.45).powi(2);
                if cur_direct != prev_direct {
                    cur_direct
                } else if cur_direct {
                    if (depth - best_depth).abs() > 2.0e-3 {
                        depth < best_depth
                    } else if is_out != best_out {
                        is_out
                    } else if (d2 - best_d2).abs() > 4.0 {
                        d2 < best_d2
                    } else {
                        abs_dev > best_abs
                    }
                } else {
                    d2 < best_d2
                }
            }
        };
        if better {
            best = Some((i, d2, is_out, abs_dev, depth));
        }
    }
    best.map(|b| b.0)
}

/// Fuses copying `raw_src` (`raw_dims`) into reused `dst` (`input.width × input.height`),
/// upscaling cleanly when `raw_dims` is half-resolution during active HiDPI drag-orbit,
/// replacing pure clear `[0,0,0,255]` pixels with the Championship viewport backdrop in ONE
/// cache-friendly pass (zero per-frame `Vec::clone()` allocation), and painting the crisp
/// native-resolution Championship Geist HUD on top.
pub fn paint_championship_hud_from_raw(
    raw_src: &[[u8; 4]],
    raw_dims: (u32, u32),
    dst: &mut Vec<[u8; 4]>,
    input: &HudRenderInput<'_>,
) -> HudPaintOutput {
    let w = input.width as usize;
    let h = input.height as usize;
    let rw = raw_dims.0 as usize;
    let rh = raw_dims.1 as usize;
    let expected = w.saturating_mul(h);
    if w < 160 || h < 160 || rw == 0 || rh == 0 || raw_src.len() != rw.saturating_mul(rh) {
        return HudPaintOutput::default();
    }
    if dst.len() != expected {
        dst.resize(expected, [0, 0, 0, 255]);
    }
    let tok = championship_tokens(input.theme);
    let is_floor = input.theme == ThemeId::Floor;
    let ui_scale: i32 = if input.scale_factor >= 1.5 { 2 } else { 1 };
    let bot_h = (if is_floor { 56 } else { 40 }) * ui_scale;
    const CLEAR_RGBA: [u8; 4] = [0, 0, 0, 255];
    let vp_top = tok.viewport;
    let vp_bot = tok.paper;
    let span = h.saturating_sub(bot_h as usize).max(1);

    if rw == w && rh == h {
        for y in 0..h {
            let t = (y.min(span) as f32) / (span as f32);
            let grad = [
                lerp_u8(vp_top[0], vp_bot[0], t),
                lerp_u8(vp_top[1], vp_bot[1], t),
                lerp_u8(vp_top[2], vp_bot[2], t),
                255,
            ];
            let row = y * w;
            let src_row = &raw_src[row..row + w];
            let dst_row = &mut dst[row..row + w];
            for (d, &s) in dst_row.iter_mut().zip(src_row.iter()) {
                *d = if s == CLEAR_RGBA { grad } else { s };
            }
        }
    } else {
        // Fast 2x / proportional nearest upscale of interactive low-res 3D drag frame while
        // keeping the Championship Geist HUD at full crisp native physical resolution!
        for y in 0..h {
            let sy = (y.saturating_mul(rh) / h).min(rh - 1);
            let t = (y.min(span) as f32) / (span as f32);
            let grad = [
                lerp_u8(vp_top[0], vp_bot[0], t),
                lerp_u8(vp_top[1], vp_bot[1], t),
                lerp_u8(vp_top[2], vp_bot[2], t),
                255,
            ];
            let src_row = &raw_src[sy * rw..(sy + 1) * rw];
            let dst_row = &mut dst[y * w..(y + 1) * w];
            if rw * 2 == w {
                for (sx, &s) in src_row.iter().enumerate() {
                    let px = if s == CLEAR_RGBA { grad } else { s };
                    let dx = sx * 2;
                    dst_row[dx] = px;
                    dst_row[dx + 1] = px;
                }
            } else {
                for (x, d) in dst_row.iter_mut().enumerate() {
                    let sx = (x.saturating_mul(rw) / w).min(rw - 1);
                    let s = src_row[sx];
                    *d = if s == CLEAR_RGBA { grad } else { s };
                }
            }
        }
    }

    paint_championship_hud_overlay_only(dst, input)
}

/// Paints the Championship viewport background + floating HUD cards + 3D defect reticle + bottom bar
/// into `rgba` and returns both clickable [`HudHitbox`] entries and occupied panel rects.
pub fn paint_championship_hud(rgba: &mut [[u8; 4]], input: &HudRenderInput<'_>) -> HudPaintOutput {
    let w = input.width as usize;
    let h = input.height as usize;
    if rgba.len() != w.saturating_mul(h) || w < 160 || h < 160 {
        return HudPaintOutput::default();
    }
    let tok = championship_tokens(input.theme);
    let is_floor = input.theme == ThemeId::Floor;
    let ui_scale: i32 = if input.scale_factor >= 1.5 { 2 } else { 1 };
    let bot_h = (if is_floor { 56 } else { 40 }) * ui_scale;

    // 1. Replace pure clear RGBA [0,0,0,255] with calm Championship viewport backdrop.
    const CLEAR_RGBA: [u8; 4] = [0, 0, 0, 255];
    let vp_top = tok.viewport;
    let vp_bot = tok.paper;
    let span = h.saturating_sub(bot_h as usize).max(1);
    for y in 0..h {
        let t = (y.min(span) as f32) / (span as f32);
        let grad =
            [lerp_u8(vp_top[0], vp_bot[0], t), lerp_u8(vp_top[1], vp_bot[1], t), lerp_u8(vp_top[2], vp_bot[2], t), 255];
        let row = y * w;
        for px in &mut rgba[row..row + w] {
            if *px == CLEAR_RGBA {
                *px = grad;
            }
        }
    }

    paint_championship_hud_overlay_only(rgba, input)
}

fn paint_championship_hud_overlay_only(rgba: &mut [[u8; 4]], input: &HudRenderInput<'_>) -> HudPaintOutput {
    let w = input.width as usize;
    let h = input.height as usize;
    let tok = championship_tokens(input.theme);
    let is_floor = input.theme == ThemeId::Floor;
    let is_hc = input.theme == ThemeId::Hc;
    let ui_scale: i32 = if input.scale_factor >= 1.5 { 2 } else { 1 };
    let sc = |v: i32| v * ui_scale;

    let btn_h = sc(if is_floor { 48 } else { 32 });
    let bot_h = sc(if is_floor { 56 } else { 40 });
    let border_w = sc(if is_hc { 2 } else { 1 });
    let mut hitboxes: Vec<HudHitbox> = Vec::new();
    let mut occupied: Vec<Rect> = Vec::new();

    let wi = w as i32;
    let hi = h as i32;
    let lw = wi / ui_scale;
    let margin = sc(16);
    let bot_rect = Rect::new(0, hi - bot_h, wi, bot_h);
    occupied.push(bot_rect);

    // 2. Top-left Floating Verdict / Status Card (capped to <= 44% viewport width so viewport center
    //    remains 100% unobstructed even on tight physical HiDPI windows like 1280x800 @ 2.0x).
    let max_card_w = ((wi * 44) / 100).max(sc(220)).min(wi - margin * 2);
    let card_w = sc(356).min(max_card_w);
    let card_rect = paint_verdict_card(
        rgba,
        (w, h),
        tok,
        input,
        margin,
        margin,
        card_w,
        btn_h,
        bot_h,
        border_w,
        ui_scale,
        &mut hitboxes,
    );
    occupied.push(card_rect);

    // 3. Top-right Signed Color Scale Card (ONLY when Aligned & evaluated and viewport has room
    //    without starving the 2x HiDPI toolbar on 1366x768@2x / 1280x800@2x displays).
    let show_scale = input.comparison.is_some_and(|(_, s)| s.stage == CompareStage::After)
        && lw >= 680
        && (ui_scale == 1 || wi >= 1680);
    if let Some((_, sum)) = input.comparison
        && show_scale
    {
        let scale_w = sc(108);
        let scale_h = sc(218);
        let scale_x = wi - scale_w - margin;
        let scale_rect = Rect::new(scale_x, margin, scale_w, scale_h);
        paint_color_scale_card(rgba, (w, h), tok, scale_rect, sum.tol_um, border_w, ui_scale);
        occupied.push(scale_rect);
    }

    // 4. Floating Top-Center Control Bar (Before/After, Tolerance +/- , PNG, Theme).
    let strip_h = btn_h + sc(8);
    let below_y = card_rect.y + card_rect.h + sc(10);
    let place_side = lw >= 920 || below_y + strip_h > hi - bot_h - sc(4);
    let ctrl_y = if place_side { margin } else { below_y };
    let ctrl_x = if place_side { card_rect.x + card_rect.w + sc(12) } else { margin };
    let ctrl_max_x = if place_side && show_scale { wi - sc(136) } else { wi - margin };
    if let Some(ctrl_rect) = paint_control_strip(
        rgba,
        (w, h),
        tok,
        input,
        ctrl_x,
        ctrl_y,
        ctrl_max_x,
        btn_h,
        border_w,
        ui_scale,
        &mut hitboxes,
    ) {
        occupied.push(ctrl_rect);
    }

    // 5. Floating Bottom-Right Camera Preset Pills (Fit, Iso, Top, Front, Side) when logical width >= 680.
    if lw >= 680
        && let Some(view_rect) = paint_view_presets(
            rgba,
            (w, h),
            tok,
            input,
            wi,
            hi - bot_h - btn_h - sc(14),
            btn_h,
            border_w,
            ui_scale,
            &mut hitboxes,
        )
    {
        occupied.push(view_rect);
    }

    // 6. 3D Projected Defect Reticle & Smart Callout Pin (Aligned comparison only).
    if let Some((cmp, sum)) = input.comparison
        && sum.stage == CompareStage::After
    {
        paint_3d_defect_callout(rgba, (w, h), tok, cmp, sum, input.focused_point_idx, input.view, &occupied, ui_scale);
    }

    // 7. Non-destructive wrapped error banner (up to 2 lines, placed cleanly to the right of
    //    card_rect when bottom-left would overlap ConfirmUnits / Partial Scan buttons!).
    if let Some(err_msg) = input.error_banner {
        let f_mono = font_scaled(FontKind::Mono13, ui_scale);
        let default_bw = (wi - margin * 2).min(sc(660));
        let default_lines = wrap_two_lines(f_mono, err_msg, (default_bw - sc(20)).max(sc(60)));
        let default_bh = if default_lines.len() > 1 { sc(52) } else { sc(34) };
        let default_by = hi - bot_h - default_bh - sc(12);
        let side_x = card_rect.x + card_rect.w + sc(12);
        let side_avail = wi - side_x - margin;
        let (bx, bw, lines, bh, by) = if default_by < card_rect.y + card_rect.h + sc(6) && side_avail >= sc(220) {
            let sbw = side_avail.min(sc(660));
            let slines = wrap_two_lines(f_mono, err_msg, (sbw - sc(20)).max(sc(60)));
            let sbh = if slines.len() > 1 { sc(52) } else { sc(34) };
            let sby = hi - bot_h - sbh - sc(12);
            (side_x, sbw, slines, sbh, sby)
        } else {
            (margin, default_bw, default_lines, default_bh, default_by)
        };
        let er = Rect::new(bx, by, bw, bh);
        // Never allow click-through to any underlying button covered by an active error banner.
        hitboxes.retain(|h| !h.rect.intersects(&er));
        fill_rounded_rect_alpha(rgba, (w, h), er, sc(8), tok.ruby_soft, 246);
        stroke_rounded_rect(rgba, (w, h), er, sc(8), tok.ruby, border_w);
        for (li, ln) in lines.iter().enumerate() {
            draw_text(rgba, (w, h), f_mono, bx + sc(10), by + sc(8) + (li as i32) * sc(19), ln, tok.ruby);
        }
        occupied.push(er);
    }

    // 8. Slim Bottom Brand + Fresh Live Readout Bar.
    paint_bottom_bar(rgba, (w, h), tok, input, bot_rect, border_w, ui_scale, &mut hitboxes);

    // 9. Centered Help Overlay Modal (on top of everything when open; clears underlying hitboxes
    //    so ConfirmUnits / ConfirmPartialScan buttons behind Help can NEVER be activated!).
    if input.show_help {
        hitboxes.clear();
        let help_rect = paint_help_modal(rgba, (w, h), tok, border_w, ui_scale);
        occupied.push(help_rect);
    }

    HudPaintOutput { hitboxes, occupied }
}

#[allow(clippy::too_many_arguments)]
fn paint_verdict_card(
    rgba: &mut [[u8; 4]],
    dims: (usize, usize),
    tok: ChampionshipTokens,
    input: &HudRenderInput<'_>,
    x: i32,
    y: i32,
    w: i32,
    btn_h: i32,
    bot_h: i32,
    border_w: i32,
    ui_scale: i32,
    hitboxes: &mut Vec<HudHitbox>,
) -> Rect {
    let sc = |v: i32| v * ui_scale;
    let hi = dims.1 as i32;
    let is_floor = input.theme == ThemeId::Floor;
    let f_sans = font_scaled(FontKind::Sans14, ui_scale);
    let f_mono = font_scaled(FontKind::Mono13, ui_scale);
    let f_hero = font_scaled(FontKind::Hero24, ui_scale);
    let f_btn = font_scaled(if is_floor { FontKind::Sans14 } else { FontKind::Sans12 }, ui_scale);

    let tight_confirm =
        input.pending_units.is_some_and(|pu| pu.partial_scale_offered && y + sc(174) + btn_h * 4 > hi - bot_h - sc(8));
    let pad = if tight_confirm { sc(8) } else { sc(14) };
    let inner_w = w - pad * 2;

    // Exact card height by mode (tight Confirm Units fit + clickable Working Cancel button).
    let card_h = if input.working_label.is_some() {
        sc(126) + btn_h
    } else if let Some(pu) = input.pending_units {
        if pu.partial_scale_offered {
            if tight_confirm {
                sc(118) + btn_h * 4
            } else {
                sc(174) + btn_h * 4
            }
        } else {
            sc(146) + btn_h * 3
        }
    } else if let Some((_, sum)) = input.comparison {
        match sum.stage {
            CompareStage::Before => sc(138) + btn_h,
            CompareStage::After => sc(248) + btn_h,
        }
    } else {
        sc(138) + btn_h
    };
    let rect = Rect::new(x, y, w, card_h);
    fill_rounded_rect_alpha(rgba, dims, rect, sc(12), tok.sheet, 244);
    stroke_rounded_rect(rgba, dims, rect, sc(12), tok.rule, border_w);

    let mut cy = y + pad;
    let cx = x + pad;

    // Mode A: Background worker busy (with explicit clickable Cancel button)
    if let Some(work_lbl) = input.working_label {
        paint_pill(rgba, dims, cx, cy, "WORKING…", tok.steel, tok.steel_soft, border_w, ui_scale, is_floor);
        cy += sc(32);
        let t = clip_to_width(f_sans, work_lbl, inner_w);
        draw_text(rgba, dims, f_sans, cx, cy, &t, tok.ink);
        cy += sc(24);
        draw_text(
            rgba,
            dims,
            f_mono,
            cx,
            cy,
            &clip_to_width(f_mono, "Aligning & comparing locally…", inner_w),
            tok.ink_2,
        );
        cy += sc(26);
        let cancel_r = Rect::new(cx, cy, inner_w, btn_h);
        paint_button(
            rgba,
            dims,
            cancel_r,
            "Cancel (Esc)",
            false,
            false,
            tok,
            input.cursor_px,
            border_w,
            f_btn,
            ui_scale,
        );
        hitboxes.push(HudHitbox {
            rect: cancel_r,
            action: HudClickAction::CancelPending,
            label: "Cancel (Esc)".to_string(),
        });
        return rect;
    }

    // Mode B: Confirm Units for 2-file Compare (independent per-file unit selectors + Cancel + Swap + Compare!)
    if let Some(pu) = input.pending_units {
        if tight_confirm {
            // Compact vertical rhythm on tight 2x HiDPI viewports (e.g. 1280x800@2x Floor) so all
            // 4 rows of full 48lp buttons stay cleanly above the bottom status bar.
            let pair_txt = clip_to_width(f_sans, &format!("Units: {} vs {}", pu.cad_label, pu.scan_label), inner_w);
            draw_text(rgba, dims, f_sans, cx, cy, &pair_txt, tok.warn);
            cy += sc(20);
        } else {
            paint_pill(rgba, dims, cx, cy, "CONFIRM UNITS", tok.warn, tok.warn_soft, border_w, ui_scale, is_floor);
            cy += sc(30);
            let pair_txt = clip_to_width(f_sans, &format!("{} vs {}", pu.cad_label, pu.scan_label), inner_w);
            draw_text(rgba, dims, f_sans, cx, cy, &pair_txt, tok.ink);
            cy += sc(24);
        }
        let lbl_step = if tight_confirm { sc(16) } else { sc(20) };
        let row_gap = if tight_confirm { sc(6) } else { sc(10) };

        // Row 1: CAD dimensions + per-file [mm] [in] [m] buttons
        let cad_hdr = format!(
            "CAD ({}): {:.1} × {:.1} × {:.1} mm{}",
            unit_short(pu.cad_unit),
            pu.cad_dims_mm[0],
            pu.cad_dims_mm[1],
            pu.cad_dims_mm[2],
            if pu.cad_declared.is_some() { " (file)" } else { "" }
        );
        draw_text(rgba, dims, f_mono, cx, cy, &clip_to_width(f_mono, &cad_hdr, inner_w), tok.ink_2);
        cy += lbl_step;
        let gap = sc(6);
        let ubw = (inner_w - gap * 2) / 3;
        for (idx, (u, lbl)) in
            [(LengthUnit::Mm, "CAD mm"), (LengthUnit::In, "CAD in"), (LengthUnit::M, "CAD m")].into_iter().enumerate()
        {
            let r = Rect::new(cx + (idx as i32) * (ubw + gap), cy, ubw, btn_h);
            let active = pu.cad_unit == u;
            paint_button(rgba, dims, r, lbl, active, false, tok, input.cursor_px, border_w, f_btn, ui_scale);
            hitboxes.push(HudHitbox { rect: r, action: HudClickAction::SetPendingCadUnit(u), label: lbl.to_string() });
        }
        cy += btn_h + row_gap;

        // Row 2: Scan dimensions + per-file [mm] [in] [m] buttons
        let scan_hdr = format!(
            "Scan ({}): {:.1} × {:.1} × {:.1} mm{}",
            unit_short(pu.scan_unit),
            pu.scan_dims_mm[0],
            pu.scan_dims_mm[1],
            pu.scan_dims_mm[2],
            if pu.scan_declared.is_some() { " (file)" } else { "" }
        );
        draw_text(rgba, dims, f_mono, cx, cy, &clip_to_width(f_mono, &scan_hdr, inner_w), tok.ink_2);
        cy += lbl_step;
        for (idx, (u, lbl)) in [(LengthUnit::Mm, "Scan mm"), (LengthUnit::In, "Scan in"), (LengthUnit::M, "Scan m")]
            .into_iter()
            .enumerate()
        {
            let r = Rect::new(cx + (idx as i32) * (ubw + gap), cy, ubw, btn_h);
            let active = pu.scan_unit == u;
            paint_button(rgba, dims, r, lbl, active, false, tok, input.cursor_px, border_w, f_btn, ui_scale);
            hitboxes.push(HudHitbox { rect: r, action: HudClickAction::SetPendingScanUnit(u), label: lbl.to_string() });
        }
        cy += btn_h + if tight_confirm { sc(6) } else { sc(12) };

        // Row 3: Cancel + Swap (X) + Compare primary CTA
        let cancel_w = sc(78).min(inner_w / 4);
        let swap_w = sc(88).min(inner_w / 3);
        let cmp_w = (inner_w - cancel_w - swap_w - gap * 2).max(sc(80));
        let cancel_r = Rect::new(cx, cy, cancel_w, btn_h);
        paint_button(rgba, dims, cancel_r, "Cancel", false, false, tok, input.cursor_px, border_w, f_btn, ui_scale);
        hitboxes.push(HudHitbox { rect: cancel_r, action: HudClickAction::CancelPending, label: "Cancel".to_string() });

        let swap_r = Rect::new(cx + cancel_w + gap, cy, swap_w, btn_h);
        paint_button(rgba, dims, swap_r, "Swap (X)", false, false, tok, input.cursor_px, border_w, f_btn, ui_scale);
        hitboxes.push(HudHitbox {
            rect: swap_r,
            action: HudClickAction::SwapPendingRoles,
            label: "Swap (X)".to_string(),
        });

        let cmp_r = Rect::new(cx + cancel_w + swap_w + gap * 2, cy, cmp_w, btn_h);
        paint_button(rgba, dims, cmp_r, "Compare", false, true, tok, input.cursor_px, border_w, f_btn, ui_scale);
        hitboxes.push(HudHitbox {
            rect: cmp_r,
            action: HudClickAction::ConfirmPendingCompare,
            label: "Compare".to_string(),
        });

        // Optional explicit Partial Scan opt-in ONLY when selected units yield a scan >10× smaller than CAD.
        if pu.partial_scale_offered {
            cy += btn_h + if tight_confirm { sc(5) } else { sc(8) };
            draw_text(
                rgba,
                dims,
                f_mono,
                cx,
                cy,
                &clip_to_width(f_mono, "Scan >10× smaller than CAD — verify units first", inner_w),
                tok.warn,
            );
            cy += if tight_confirm { sc(16) } else { sc(20) };
            let part_r = Rect::new(cx, cy, inner_w, btn_h);
            paint_action_btn(
                rgba,
                dims,
                part_r,
                "Compare Anyway (Partial Scan)",
                tok.warn,
                tok.warn_soft,
                tok.warn,
                input.cursor_px,
                border_w,
                f_btn,
                ui_scale,
            );
            hitboxes.push(HudHitbox {
                rect: part_r,
                action: HudClickAction::ConfirmPartialScan,
                label: "Compare Anyway (Partial Scan)".to_string(),
            });
        }
        return rect;
    }

    // Mode C: Active Scan-to-CAD Comparison (Sample or User 2-file)
    if let Some((cmp, sum)) = input.comparison {
        let (fg, bg) = match sum.verdict {
            VerdictKind::InTolerance => (tok.ok, tok.ok_soft),
            VerdictKind::OutOfTolerance => (tok.ruby, tok.ruby_soft),
            VerdictKind::NotLinedUp | VerdictKind::SampledZeroOut | VerdictKind::PartialCoverage => {
                (tok.warn, tok.warn_soft)
            }
        };
        let badge_w = paint_pill(rgba, dims, cx, cy, sum.verdict.badge_text(), fg, bg, border_w, ui_scale, is_floor);
        // Persistent Sample, Partial Scan, or Sampled 5k right-aligned badge (compact fallback
        // guarantees visibility even on 1280x800@2x Shop Floor where inner_w is tight!).
        let right_tag_pair: Option<(&str, &str)> = if cmp.is_sample {
            Some(("Sample", "Sample"))
        } else if sum.is_partial_scan {
            Some(("Partial Scan", "Partial"))
        } else if sum.is_sampled {
            Some(("5k Subset", "5k"))
        } else {
            None
        };
        if let Some((full_tag, short_tag)) = right_tag_pair {
            let full_w = measure_text(f_btn, full_tag) + sc(16);
            let short_w = measure_text(f_btn, short_tag) + sc(16);
            let chosen = if cx + badge_w + full_w + sc(6) <= x + w - pad {
                Some((full_tag, full_w))
            } else if cx + badge_w + short_w + sc(6) <= x + w - pad {
                Some((short_tag, short_w))
            } else {
                None
            };
            if let Some((tag, tag_w)) = chosen {
                paint_pill(
                    rgba,
                    dims,
                    x + w - pad - tag_w,
                    cy,
                    tag,
                    tok.warn,
                    tok.warn_soft,
                    border_w,
                    ui_scale,
                    is_floor,
                );
            }
        }
        cy += sc(32);

        let title_str =
            if cmp.is_sample { cmp.cad_label.clone() } else { format!("{} vs {}", cmp.cad_label, cmp.scan_label) };
        draw_text(rgba, dims, f_sans, cx, cy, &clip_to_width(f_sans, &title_str, inner_w), tok.ink);
        cy += sc(22);

        if sum.stage == CompareStage::Before {
            draw_text(rgba, dims, f_mono, cx, cy + sc(2), &clip_to_width(f_mono, &sum.margin_text, inner_w), tok.warn);
            cy += sc(24);
            draw_text(rgba, dims, f_mono, cx, cy, &clip_to_width(f_mono, &sum.sub_text, inner_w), tok.ink_2);
            cy += sc(28);
            let btn_r = Rect::new(cx, cy, inner_w, btn_h);
            paint_button(
                rgba,
                dims,
                btn_r,
                "Line it up  (Enter)",
                false,
                true,
                tok,
                input.cursor_px,
                border_w,
                f_btn,
                ui_scale,
            );
            hitboxes.push(HudHitbox {
                rect: btn_r,
                action: HudClickAction::SetStage(CompareStage::After),
                label: "Line it up".to_string(),
            });
            return rect;
        }

        // Aligned: Hero24 Worst Deviation + clean unit suffix
        if let Some(num_part) = sum.headline_text.strip_suffix(" mm") {
            let nw = measure_text(f_hero, num_part);
            draw_text(rgba, dims, f_hero, cx, cy, num_part, tok.ink);
            draw_text(rgba, dims, f_sans, cx + nw + sc(6), cy + sc(8), "mm", tok.ink_2);
        } else {
            draw_text(rgba, dims, f_hero, cx, cy, &sum.headline_text, tok.ink);
        }
        cy += sc(34);
        let margin_col = match sum.verdict {
            VerdictKind::InTolerance => tok.ok,
            VerdictKind::OutOfTolerance => tok.ruby,
            _ => tok.warn,
        };
        let margin_display = if measure_text(f_mono, &sum.margin_text) <= inner_w {
            sum.margin_text.clone()
        } else {
            sum.margin_text
                .replace(" over the ±", " over ±")
                .replace(" limit", "")
                .replace(" to spare inside ±", " inside ±")
        };
        draw_text(rgba, dims, f_mono, cx, cy, &clip_to_width(f_mono, &margin_display, inner_w), margin_col);
        cy += sc(22);

        // Vector Go/No-Go Tolerance Gauge
        paint_tolerance_gauge(
            rgba,
            dims,
            tok,
            Rect::new(cx, cy, inner_w, sc(36)),
            sum.worst_dev_mm.unwrap_or(0.0),
            sum.tol_um * 1.0e-3,
            sum.verdict,
            ui_scale,
        );
        cy += sc(42);

        draw_text(rgba, dims, f_mono, cx, cy, &clip_to_width(f_mono, &sum.sub_text, inner_w), tok.ink_2);
        cy += sc(22);

        // Spacious 2x2 CVD-safe count grid with crisp native vector icons (never drops Under count!).
        let col2_x = cx + inner_w / 2;
        let icon_r = sc(4);
        let row_h = sc(20);
        // Row 1: Over (tri up) | Near (diamond)
        draw_tri_up(rgba, dims, cx + icon_r, cy + sc(8), icon_r, tok.ruby);
        draw_text(rgba, dims, f_mono, cx + icon_r * 2 + sc(6), cy, &format!("{} over", sum.n_over), tok.ruby);
        draw_diamond(rgba, dims, col2_x + icon_r, cy + sc(8), icon_r, tok.warn);
        draw_text(rgba, dims, f_mono, col2_x + icon_r * 2 + sc(6), cy, &format!("{} near", sum.n_near), tok.warn);
        cy += row_h;
        // Row 2: In (circle) | Under (tri down)
        draw_circle(rgba, dims, cx + icon_r, cy + sc(8), icon_r, tok.ok);
        draw_text(rgba, dims, f_mono, cx + icon_r * 2 + sc(6), cy, &format!("{} in", sum.n_in), tok.ok);
        draw_tri_down(rgba, dims, col2_x + icon_r, cy + sc(8), icon_r, tok.steel);
        draw_text(rgba, dims, f_mono, col2_x + icon_r * 2 + sc(6), cy, &format!("{} under", sum.n_under), tok.steel);
        cy += sc(24);

        // Focus Worst (W) & Next Defect (N) buttons
        let has_multi_fail = sum.failing_indices.len() > 1;
        let gap = sc(8);
        let focus_w = if has_multi_fail { (inner_w - gap) / 2 } else { inner_w };
        let focus_r = Rect::new(cx, cy, focus_w, btn_h);
        let focus_danger = !sum.failing_indices.is_empty();
        paint_action_btn(
            rgba,
            dims,
            focus_r,
            "Focus Worst (W)",
            if focus_danger { tok.ruby } else { tok.ink },
            if focus_danger { tok.ruby_soft } else { tok.elevated },
            if focus_danger { tok.ruby } else { tok.rule },
            input.cursor_px,
            border_w,
            f_btn,
            ui_scale,
        );
        hitboxes.push(HudHitbox {
            rect: focus_r,
            action: HudClickAction::FocusWorst,
            label: "Focus Worst (W)".to_string(),
        });

        if has_multi_fail {
            let fail_pos = input.focused_point_idx.and_then(|fi| sum.failing_indices.iter().position(|&x| x == fi));
            let next_lbl = match fail_pos {
                Some(pos) => format!("Next {}/{} (N)", pos + 1, sum.failing_indices.len()),
                None => format!("Next · {} out", sum.failing_indices.len()),
            };
            let next_r = Rect::new(cx + focus_w + gap, cy, inner_w - focus_w - gap, btn_h);
            paint_button(rgba, dims, next_r, &next_lbl, false, false, tok, input.cursor_px, border_w, f_btn, ui_scale);
            hitboxes.push(HudHitbox { rect: next_r, action: HudClickAction::NextDefect, label: next_lbl });
        }
        return rect;
    }

    // Mode D: Single File View Only
    let (badge_txt, badge_fg, badge_bg) = match input.single_inspect_summary {
        Some((b, _, true)) => (b, tok.ok, tok.ok_soft),
        Some((b, _, false)) => (b, tok.warn, tok.warn_soft),
        None => ("VIEW ONLY · NO TOLERANCE", tok.steel, tok.steel_soft),
    };
    paint_pill(rgba, dims, cx, cy, badge_txt, badge_fg, badge_bg, border_w, ui_scale, is_floor);
    cy += sc(32);
    draw_text(rgba, dims, f_sans, cx, cy, &clip_to_width(f_sans, input.part_title, inner_w), tok.ink);
    cy += sc(22);
    let sub = input.single_inspect_summary.map(|(_, s, _)| s).unwrap_or(input.part_meta);
    draw_text(rgba, dims, f_mono, cx, cy, &clip_to_width(f_mono, sub, inner_w), tok.ink_2);
    cy += sc(20);
    draw_text(
        rgba,
        dims,
        f_mono,
        cx,
        cy,
        &clip_to_width(f_mono, "Drop a second file (CAD or scan) to compare", inner_w),
        tok.steel,
    );
    cy += sc(28);
    let btn_r = Rect::new(cx, cy, inner_w, btn_h);
    paint_button(rgba, dims, btn_r, "Inspect Part (I)", false, false, tok, input.cursor_px, border_w, f_btn, ui_scale);
    hitboxes.push(HudHitbox {
        rect: btn_r,
        action: HudClickAction::RunInspection,
        label: "Inspect Part (I)".to_string(),
    });
    rect
}

#[allow(clippy::too_many_arguments)]
fn paint_control_strip(
    rgba: &mut [[u8; 4]],
    dims: (usize, usize),
    tok: ChampionshipTokens,
    input: &HudRenderInput<'_>,
    x0: i32,
    y: i32,
    max_x: i32,
    btn_h: i32,
    border_w: i32,
    ui_scale: i32,
    hitboxes: &mut Vec<HudHitbox>,
) -> Option<Rect> {
    let sc = |v: i32| v * ui_scale;
    let is_floor = input.theme == ThemeId::Floor;
    let f_mono = font_scaled(FontKind::Mono13, ui_scale);
    let f_btn = font_scaled(if is_floor { FontKind::Sans14 } else { FontKind::Sans12 }, ui_scale);

    let gap = sc(4);
    let pad = sc(4);
    let mut items: Vec<(String, i32, bool, HudClickAction)> = Vec::new();

    if let Some((_, sum)) = input.comparison {
        let is_before = sum.stage == CompareStage::Before;
        items.push((
            "Before".to_string(),
            sc(60).max(btn_h),
            is_before,
            HudClickAction::SetStage(CompareStage::Before),
        ));
        items.push(("After".to_string(), sc(54).max(btn_h), !is_before, HudClickAction::SetStage(CompareStage::After)));
        items.push(("−".to_string(), btn_h, false, HudClickAction::StepTolerance(-1)));
        let tol_lbl = format!("±{:.3} mm", sum.tol_um * 1.0e-3);
        let tol_w = measure_text(f_mono, &tol_lbl) + sc(14);
        items.push((tol_lbl, tol_w, false, HudClickAction::StepTolerance(0)));
        items.push(("+".to_string(), btn_h, false, HudClickAction::StepTolerance(1)));
    }
    items.push(("PNG (S)".to_string(), sc(64).max(btn_h), false, HudClickAction::CaptureScreenshot));
    items.push(("HTML (E)".to_string(), sc(70).max(btn_h), false, HudClickAction::ExportShareHtml));
    let theme_lbl = match input.theme {
        ThemeId::Dark => "Dark",
        ThemeId::Light => "Light",
        ThemeId::Hc => "HC",
        ThemeId::Floor => "Floor",
    }
    .to_string();
    let theme_w = (measure_text(f_btn, &theme_lbl) + sc(16)).max(btn_h);
    items.push((theme_lbl, theme_w, false, HudClickAction::CycleTheme));

    let row_w = |list: &[(String, i32, bool, HudClickAction)]| -> i32 {
        list.iter().map(|i| i.1).sum::<i32>() + (list.len().saturating_sub(1) as i32) * gap + pad * 2
    };
    let avail = max_x - x0;

    // Build 1 row when everything fits, or gracefully wrap into 2 or 3 clean rows (never dropping
    // Before/After, tolerance +/-, PNG, or HTML controls even on 1280x800@2x or 1366x768@2x Floor!).
    let mut rows: Vec<Vec<(String, i32, bool, HudClickAction)>> = Vec::new();
    if row_w(&items) <= avail {
        rows.push(items);
    } else if input.comparison.is_some() && items.len() >= 7 {
        // 2-row layout: Row 1 [Before, After, PNG (S), HTML (E)], Row 2 [-, ±tol, +, Theme (if fits)]
        let mut r1 = vec![items[0].clone(), items[1].clone(), items[5].clone(), items[6].clone()];
        let mut r2 = vec![items[2].clone(), items[3].clone(), items[4].clone()];
        if items.len() >= 8 {
            let mut r1_t = r1.clone();
            r1_t.push(items[7].clone());
            if row_w(&r1_t) <= avail {
                r1 = r1_t;
            } else {
                let mut r2_t = r2.clone();
                r2_t.push(items[7].clone());
                if row_w(&r2_t) <= avail {
                    r2 = r2_t;
                }
            }
        }
        if row_w(&r1) <= avail && row_w(&r2) <= avail {
            rows.push(r1);
            rows.push(r2);
        } else {
            // 3-row responsive fallback for ultra-tight HiDPI widths (keeps every primary control!)
            let ra = vec![items[0].clone(), items[1].clone()];
            let rb = vec![items[2].clone(), items[3].clone(), items[4].clone()];
            let mut rc = vec![items[5].clone(), items[6].clone()];
            if items.len() >= 8 {
                let mut rc_t = rc.clone();
                rc_t.push(items[7].clone());
                if row_w(&rc_t) <= avail {
                    rc = rc_t;
                }
            }
            if row_w(&ra) <= avail && row_w(&rb) <= avail && row_w(&rc) <= avail {
                rows.push(ra);
                rows.push(rb);
                rows.push(rc);
            } else {
                return None;
            }
        }
    } else {
        if row_w(&items) > avail && items.len() > 1 {
            items.pop();
        }
        if row_w(&items) <= avail {
            rows.push(items);
        } else {
            return None;
        }
    }

    let final_w = rows.iter().map(|r| row_w(r)).max().unwrap_or(0);
    let final_h = (rows.len() as i32) * btn_h + (rows.len().saturating_sub(1) as i32) * gap + pad * 2;
    if final_w <= 0 || x0 + final_w > max_x {
        return None;
    }

    let strip_rect = Rect::new(x0, y, final_w, final_h);
    fill_rounded_rect_alpha(rgba, dims, strip_rect, sc(10), tok.sheet, 240);
    stroke_rounded_rect(rgba, dims, strip_rect, sc(10), tok.rule, border_w);

    for (ri, row) in rows.into_iter().enumerate() {
        let mut cx = x0 + pad;
        let ry = y + pad + (ri as i32) * (btn_h + gap);
        for (lbl, bw, active, action) in row {
            let r = Rect::new(cx, ry, bw, btn_h);
            if action == HudClickAction::StepTolerance(0) {
                fill_rounded_rect_alpha(rgba, dims, r, sc(6), tok.paper, 242);
                let tw = measure_text(f_mono, &lbl);
                let lh = font_line_height(f_mono);
                draw_text(rgba, dims, f_mono, r.x + (r.w - tw) / 2, r.y + (r.h - lh) / 2, &lbl, tok.ink);
            } else {
                paint_button(rgba, dims, r, &lbl, active, false, tok, input.cursor_px, border_w, f_btn, ui_scale);
                hitboxes.push(HudHitbox { rect: r, action, label: lbl });
            }
            cx += bw + gap;
        }
    }
    Some(strip_rect)
}

#[allow(clippy::too_many_arguments)]
fn paint_view_presets(
    rgba: &mut [[u8; 4]],
    dims: (usize, usize),
    tok: ChampionshipTokens,
    input: &HudRenderInput<'_>,
    win_w: i32,
    y: i32,
    btn_h: i32,
    border_w: i32,
    ui_scale: i32,
    hitboxes: &mut Vec<HudHitbox>,
) -> Option<Rect> {
    let sc = |v: i32| v * ui_scale;
    let is_floor = input.theme == ThemeId::Floor;
    let f_btn = font_scaled(if is_floor { FontKind::Sans14 } else { FontKind::Sans12 }, ui_scale);
    let presets = [
        ("Fit", sc(44).max(btn_h), HudClickAction::ResetView),
        ("Iso", sc(44).max(btn_h), HudClickAction::Preset(ViewPreset::Iso)),
        ("Top", sc(46).max(btn_h), HudClickAction::Preset(ViewPreset::Top)),
        ("Front", sc(58).max(btn_h), HudClickAction::Preset(ViewPreset::Front)),
        ("Side", sc(48).max(btn_h), HudClickAction::Preset(ViewPreset::Side)),
    ];
    let gap = sc(4);
    let pad = sc(4);
    let total_w: i32 = presets.iter().map(|p| p.1).sum::<i32>() + (presets.len() as i32 - 1) * gap + pad * 2;
    let x0 = win_w - total_w - sc(16);
    if x0 < sc(360) {
        return None;
    }
    let rect = Rect::new(x0, y, total_w, btn_h + pad * 2);
    fill_rounded_rect_alpha(rgba, dims, rect, sc(10), tok.sheet, 240);
    stroke_rounded_rect(rgba, dims, rect, sc(10), tok.rule, border_w);

    let mut cx = x0 + pad;
    for (lbl, bw, act) in presets {
        let r = Rect::new(cx, y + pad, bw, btn_h);
        paint_button(rgba, dims, r, lbl, false, false, tok, input.cursor_px, border_w, f_btn, ui_scale);
        hitboxes.push(HudHitbox { rect: r, action: act, label: lbl.to_string() });
        cx += bw + gap;
    }
    Some(rect)
}

#[allow(clippy::too_many_arguments)]
fn paint_tolerance_gauge(
    rgba: &mut [[u8; 4]],
    dims: (usize, usize),
    tok: ChampionshipTokens,
    rect: Rect,
    worst_mm: f64,
    tol_mm: f64,
    verdict: VerdictKind,
    ui_scale: i32,
) {
    let sc = |v: i32| v * ui_scale;
    let f_mono = font_scaled(FontKind::Mono13, ui_scale);
    let pad = sc(6);
    let bar_x = rect.x + pad;
    let bar_y = rect.y + sc(8);
    let bar_w = (rect.w - pad * 2).max(sc(40));
    let bar_h = sc(8);
    let x_lo = bar_x + ((bar_w as f64) * 0.24).round() as i32;
    let x_mid = bar_x + bar_w / 2;
    let x_hi = bar_x + ((bar_w as f64) * 0.76).round() as i32;

    fill_rect(rgba, dims, Rect::new(bar_x, bar_y, bar_w, bar_h), tok.elevated);
    fill_rect_alpha(rgba, dims, Rect::new(x_lo, bar_y, (x_hi - x_lo).max(1), bar_h), tok.ok, 76);
    stroke_rect(rgba, dims, Rect::new(bar_x, bar_y, bar_w, bar_h), tok.rule, ui_scale);

    fill_rect(rgba, dims, Rect::new(x_lo - ui_scale, bar_y - sc(2), sc(2), bar_h + sc(4)), tok.ok);
    fill_rect(rgba, dims, Rect::new(x_hi - ui_scale, bar_y - sc(2), sc(2), bar_h + sc(4)), tok.ok);
    fill_rect(rgba, dims, Rect::new(x_mid, bar_y - sc(2), ui_scale, bar_h + sc(4)), tok.ink_2);

    let ratio = (worst_mm / tol_mm.max(1e-6)).clamp(-1.85, 1.85);
    let nx = x_mid + (ratio * (bar_w as f64) * 0.26).round() as i32;
    let ny = bar_y + bar_h / 2;
    let needle_col = match verdict {
        VerdictKind::InTolerance => tok.ok,
        VerdictKind::OutOfTolerance => tok.ruby,
        _ => tok.warn,
    };
    draw_diamond(rgba, dims, nx, ny, sc(7), tok.sheet);
    draw_diamond(rgba, dims, nx, ny, sc(5), needle_col);

    let lo_lbl = format!("−{tol_mm:.3}");
    let hi_lbl = format!("+{tol_mm:.3} mm");
    let ty = bar_y + bar_h + sc(4);
    let lo_w = measure_text(f_mono, &lo_lbl);
    let hi_w = measure_text(f_mono, &hi_lbl);
    draw_text(rgba, dims, f_mono, (x_lo - lo_w / 2).max(rect.x), ty, &lo_lbl, tok.ink_2);
    draw_text(rgba, dims, f_mono, x_mid - sc(4), ty, "0", tok.ink_2);
    draw_text(rgba, dims, f_mono, (x_hi - hi_w / 2).min(rect.x + rect.w - hi_w), ty, &hi_lbl, tok.ink_2);
}

#[allow(clippy::too_many_arguments)]
fn paint_color_scale_card(
    rgba: &mut [[u8; 4]],
    dims: (usize, usize),
    tok: ChampionshipTokens,
    rect: Rect,
    tol_um: f64,
    border_w: i32,
    ui_scale: i32,
) {
    let sc = |v: i32| v * ui_scale;
    let f_lbl = font_scaled(FontKind::Sans12, ui_scale);
    let f_mono = font_scaled(FontKind::Mono13, ui_scale);
    fill_rounded_rect_alpha(rgba, dims, rect, sc(12), tok.sheet, 240);
    stroke_rounded_rect(rgba, dims, rect, sc(12), tok.rule, border_w);

    let bx = rect.x + sc(12);
    let by = rect.y + sc(30);
    let bw = sc(14);
    let bh = sc(156);
    draw_text(rgba, dims, f_lbl, bx, rect.y + sc(8), "+ Over (mm)", tok.ink);
    draw_text(rgba, dims, f_lbl, bx, rect.y + rect.h - sc(22), "− Under", tok.ink);

    let tol_m = tol_um_to_m(tol_um);
    for row in 0..bh {
        let frac = 1.0 - (row as f64 / (bh - 1).max(1) as f64) * 2.0; // +2T top -> -2T bottom
        let c = signed_dev_srgb(frac * 2.0 * tol_m, tol_um);
        let col = [
            (c[0] * 255.0).round().clamp(0.0, 255.0) as u8,
            (c[1] * 255.0).round().clamp(0.0, 255.0) as u8,
            (c[2] * 255.0).round().clamp(0.0, 255.0) as u8,
            255,
        ];
        fill_rect(rgba, dims, Rect::new(bx, by + row, bw, 1), col);
    }
    stroke_rect(rgba, dims, Rect::new(bx, by, bw, bh), tok.ink, ui_scale);

    let t_mm = tol_um * 1.0e-3;
    let ticks = [
        (0.0, format!("+{:.3}", t_mm * 2.0), false),
        (0.25, format!("+{:.3}", t_mm), true),
        (0.5, "0.000".to_string(), false),
        (0.75, format!("−{:.3}", t_mm), true),
        (1.0, format!("−{:.3}", t_mm * 2.0), false),
    ];
    for (pos, txt, is_tol) in ticks {
        let ty = by + ((bh as f64) * pos).round() as i32;
        if is_tol {
            fill_rect(rgba, dims, Rect::new(bx - sc(2), ty - ui_scale, bw + sc(8), sc(2)), tok.ink);
        } else {
            fill_rect(rgba, dims, Rect::new(bx + bw, ty, sc(5), ui_scale), tok.ink_2);
        }
        draw_text(rgba, dims, f_mono, bx + bw + sc(9), ty - sc(7), &txt, if is_tol { tok.ink } else { tok.ink_2 });
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_3d_defect_callout(
    rgba: &mut [[u8; 4]],
    dims: (usize, usize),
    tok: ChampionshipTokens,
    cmp: &ScanComparison,
    sum: &ComparisonSummary,
    focused_idx: Option<usize>,
    view: &ViewState,
    occupied: &[Rect],
    ui_scale: i32,
) {
    let sc = |v: i32| v * ui_scale;
    let f_mono = font_scaled(FontKind::Mono13, ui_scale);
    let target_idx = focused_idx.or(sum.worst_idx);
    let Some(idx) = target_idx else {
        return;
    };
    let Some(pt) = cmp.points.get(idx) else {
        return;
    };
    let Some(dev_m) = pt.after_dev_m else {
        return;
    };
    // Project the EXACT lifted display coordinate rendered by `viewport.rs` (< 0.5 px match at all zooms!),
    // skipping any point cut away by an active section clip plane so clipped defects never leave floating reticles.
    let disp_pos = cmp.display_point_m(idx, sum.stage);
    if is_clipped_by_planes(disp_pos, &view.clips) {
        return;
    }
    let Some((sx, sy, _)) = project_point_3d(disp_pos, view, dims.0 as u32, dims.1 as u32) else {
        return;
    };
    let px = sx.round() as i32;
    let py = sy.round() as i32;
    let wi = dims.0 as i32;
    let hi = dims.1 as i32;
    if px < sc(8) || py < sc(8) || px >= wi - sc(8) || py >= hi - sc(8) {
        return;
    }
    // Never paint a 3D defect marker or floating callout on top of an occupied HUD panel
    // (for example on compact 1280x800 @ 2.0x Shop Floor displays before Focus Worst centers it).
    if occupied.iter().any(|o| o.contains(px, py)) {
        return;
    }

    let is_focused = focused_idx.is_some();
    let dev_mm = dev_m * 1.0e3;
    let zone = classify_deviation(dev_m, sum.tol_um);
    let status_col = match zone {
        DevZone::Over => tok.ruby,
        DevZone::Under => tok.steel,
        DevZone::Near => tok.warn,
        DevZone::In => tok.ok,
    };

    if is_focused {
        draw_corner_reticle(rgba, dims, px, py, sc(14), tok.accent, tok.paper, ui_scale);
    } else {
        draw_diamond(rgba, dims, px, py, sc(7), tok.paper);
        draw_diamond(rgba, dims, px, py, sc(5), status_col);
    }

    let sign = if dev_mm >= 0.0 { "+" } else { "" };
    let is_worst = sum.worst_idx == Some(idx);
    // Honest label by actual classification: never label a passing point "Defect"!
    let tag = if is_worst {
        format!("Worst #{} {sign}{dev_mm:.4} mm", pt.source_idx)
    } else {
        match zone {
            DevZone::Over | DevZone::Under => format!("Out #{} {sign}{dev_mm:.4} mm", pt.source_idx),
            DevZone::Near => format!("Near #{} {sign}{dev_mm:.4} mm", pt.source_idx),
            DevZone::In => format!("Pt #{} {sign}{dev_mm:.4} mm", pt.source_idx),
        }
    };
    let tag_w = measure_text(f_mono, &tag) + sc(18);
    let tag_h = sc(24);

    // Collect projected pixels of OTHER visible failing points so the callout avoids covering defect #22!
    let mut other_fail_rects: Vec<Rect> = Vec::new();
    for &fi in &sum.failing_indices {
        if fi == idx {
            continue;
        }
        let fp = cmp.display_point_m(fi, sum.stage);
        if is_clipped_by_planes(fp, &view.clips) {
            continue;
        }
        if let Some((fx, fy, _)) = project_point_3d(fp, view, dims.0 as u32, dims.1 as u32) {
            other_fail_rects.push(Rect::new(fx.round() as i32 - sc(12), fy.round() as i32 - sc(12), sc(24), sc(24)));
        }
    }

    // Score candidate offsets: require in-bounds + zero HUD overlap, preferring zero other-defect overlap!
    let candidates = [
        (px + sc(26), py - sc(46)),
        (px - tag_w - sc(26), py - sc(46)),
        (px + sc(26), py + sc(24)),
        (px - tag_w - sc(26), py + sc(24)),
        (px + sc(30), py - tag_h / 2),
        (px + sc(18), py + sc(48)),
    ];
    let mut best_rect: Option<Rect> = None;
    let mut best_penalty = i32::MAX;
    for (cx, cy) in candidates {
        let r = Rect::new(cx, cy, tag_w, tag_h);
        let in_bounds = r.x >= sc(10) && r.y >= sc(10) && r.x + r.w <= wi - sc(10) && r.y + r.h <= hi - sc(56);
        let hud_hits = occupied.iter().filter(|o| o.intersects(&r)).count() as i32;
        if !in_bounds || hud_hits > 0 {
            continue;
        }
        let fail_hits = other_fail_rects.iter().filter(|o| o.intersects(&r)).count() as i32;
        let pen = fail_hits * 5;
        if pen < best_penalty {
            best_penalty = pen;
            best_rect = Some(r);
        }
    }
    let Some(best_rect) = best_rect else {
        return;
    };

    let anchor_x = if best_rect.x >= px { best_rect.x } else { best_rect.x + best_rect.w };
    let anchor_y = best_rect.y + best_rect.h / 2;
    draw_line(rgba, dims, px, py, anchor_x, anchor_y, tok.paper, sc(3));
    draw_line(rgba, dims, px, py, anchor_x, anchor_y, status_col, ui_scale);

    fill_rounded_rect_alpha(rgba, dims, best_rect, sc(6), tok.sheet, 246);
    stroke_rounded_rect(rgba, dims, best_rect, sc(6), status_col, ui_scale);
    draw_text(rgba, dims, f_mono, best_rect.x + sc(9), best_rect.y + sc(4), &tag, tok.ink);
}

#[allow(clippy::too_many_arguments)]
fn paint_bottom_bar(
    rgba: &mut [[u8; 4]],
    dims: (usize, usize),
    tok: ChampionshipTokens,
    input: &HudRenderInput<'_>,
    rect: Rect,
    border_w: i32,
    ui_scale: i32,
    hitboxes: &mut Vec<HudHitbox>,
) {
    let sc = |v: i32| v * ui_scale;
    let is_floor = input.theme == ThemeId::Floor;
    let f_sans = font_scaled(FontKind::Sans14, ui_scale);
    let f_mono = font_scaled(FontKind::Mono13, ui_scale);
    let f_btn = font_scaled(if is_floor { FontKind::Sans14 } else { FontKind::Sans12 }, ui_scale);

    fill_rect(rgba, dims, rect, tok.sheet);
    fill_rect(rgba, dims, Rect::new(rect.x, rect.y, rect.w, border_w), tok.rule);

    let mid_y = rect.y + rect.h / 2;
    draw_fiducial_logo(rgba, dims, rect.x + sc(12), mid_y - sc(9), sc(18), tok.ink, tok.accent);
    draw_text(rgba, dims, f_sans, rect.x + sc(38), mid_y - sc(9), "Metrology Maven", tok.ink);

    let short_be = if input.backend_label.contains("wgpu") { "GPU" } else { "CPU" };
    let be_txt = format!("{short_be} · {:.0} ms", input.elapsed_ms);
    let be_w = measure_text(f_mono, &be_txt);
    let help_w = sc(if is_floor { 88 } else { 72 });
    let help_h = sc(if is_floor { 48 } else { 32 });
    let help_r = Rect::new(rect.x + rect.w - help_w - sc(10), rect.y + (rect.h - help_h) / 2, help_w, help_h);
    paint_button(
        rgba,
        dims,
        help_r,
        "Help (H)",
        input.show_help,
        false,
        tok,
        input.cursor_px,
        border_w,
        f_btn,
        ui_scale,
    );
    hitboxes.push(HudHitbox { rect: help_r, action: HudClickAction::ToggleHelp, label: "Help (H)".to_string() });

    let be_x = help_r.x - be_w - sc(14);
    if be_x > rect.x + sc(220) {
        draw_text(rgba, dims, f_mono, be_x, mid_y - sc(8), &be_txt, tok.ink_2);
    }

    let readout_x = rect.x + sc(170);
    let readout_max = (be_x - sc(16)).max(readout_x + sc(40));
    let (readout, readout_col) = derive_live_readout(input, tok);
    if readout_max > readout_x + sc(40) {
        fill_rect(rgba, dims, Rect::new(readout_x - sc(10), rect.y + sc(8), ui_scale, rect.h - sc(16)), tok.rule);
        let clipped = clip_to_width(f_mono, &readout, readout_max - readout_x);
        draw_text(rgba, dims, f_mono, readout_x, mid_y - sc(8), &clipped, readout_col);
    }
}

fn derive_live_readout(input: &HudRenderInput<'_>, tok: ChampionshipTokens) -> (String, [u8; 4]) {
    // 1. Explicit transient action toast (e.g. "Saved PNG ...") always surfaces immediately!
    if let Some(toast) = input.toast_text
        && !toast.is_empty()
    {
        return (toast.to_string(), tok.ok);
    }
    if let Some((cmp, sum)) = input.comparison {
        if let Some(pt_idx) = input.hovered_point_idx.or(input.focused_point_idx) {
            let txt = cmp.format_point_readout(pt_idx, sum.stage, sum.tol_um);
            let col = if sum.stage == CompareStage::Before {
                tok.warn
            } else if let Some(dev_m) = cmp.points.get(pt_idx).and_then(|p| p.after_dev_m) {
                match classify_deviation(dev_m, sum.tol_um) {
                    DevZone::Over => tok.ruby,
                    DevZone::Under => tok.steel,
                    DevZone::Near => tok.warn,
                    DevZone::In => tok.ok,
                }
            } else {
                tok.ink_2
            };
            return (txt, col);
        }
        return match sum.stage {
            CompareStage::Before => ("Raw scan pose · Click Line it up or press Enter/A".to_string(), tok.warn),
            CompareStage::After => (
                if !input.status_hint.is_empty() {
                    input.status_hint.to_string()
                } else {
                    "Drag orbit · Scroll zoom · Hover points · Drop CAD + Scan anytime".to_string()
                },
                tok.ink_2,
            ),
        };
    }
    (
        if !input.status_hint.is_empty() {
            input.status_hint.to_string()
        } else {
            "Drag orbit · Shift+drag pan · Drop 1 file to view or 2 files to compare".to_string()
        },
        tok.ink_2,
    )
}

fn paint_help_modal(
    rgba: &mut [[u8; 4]],
    dims: (usize, usize),
    tok: ChampionshipTokens,
    border_w: i32,
    ui_scale: i32,
) -> Rect {
    let sc = |v: i32| v * ui_scale;
    let f_sans = font_scaled(FontKind::Sans14, ui_scale);
    let f_mono = font_scaled(FontKind::Mono13, ui_scale);
    let w = dims.0 as i32;
    let h = dims.1 as i32;
    let lines = [
        ("Metrology Maven Studio — Keyboard & Mouse Shortcuts", true),
        ("Orbit: Left-drag  ·  Pan: Right-drag or Shift+drag  ·  Zoom: Wheel / + / −", false),
        ("Views: 1 Iso  ·  2 Top  ·  3 Front  ·  4 Side  ·  R / Home Fit part", false),
        ("Compare: W Focus Worst  ·  N / Shift+N Next/Prev Out  ·  A / B Align toggle", false),
        ("Tolerance: , Tighter  ·  . Looser  ·  Enter Primary action  ·  X Swap files", false),
        ("Section: [ / ] Z-clip slice  ·  \\ Clear clip  ·  O Shading  ·  T Cycle theme", false),
        ("Export & Files: S Save PNG  ·  E Share 3D HTML  ·  I Inspect  ·  Drop 1 or 2 files", false),
        ("Esc Close help / cancel confirm / clear focus  ·  Ctrl+Q Quit", false),
    ];
    let box_w = sc(608).min(w - sc(32)).max(sc(260));
    let box_h = (lines.len() as i32) * sc(24) + sc(34);
    let rect = Rect::new((w - box_w) / 2, (h - box_h) / 2, box_w, box_h);
    fill_rounded_rect_alpha(rgba, dims, rect, sc(12), tok.sheet, 250);
    stroke_rounded_rect(rgba, dims, rect, sc(12), tok.accent, border_w.max(ui_scale));

    let mut cy = rect.y + sc(18);
    for (text, is_head) in lines {
        let font = if is_head { f_sans } else { f_mono };
        let col = if is_head { tok.accent } else { tok.ink };
        let clipped = clip_to_width(font, text, box_w - sc(32));
        draw_text(rgba, dims, font, rect.x + sc(16), cy, &clipped, col);
        cy += sc(24);
    }
    rect
}

#[allow(clippy::too_many_arguments)]
fn paint_pill(
    rgba: &mut [[u8; 4]],
    dims: (usize, usize),
    x: i32,
    y: i32,
    text: &str,
    fg: [u8; 4],
    bg: [u8; 4],
    border_w: i32,
    ui_scale: i32,
    is_floor: bool,
) -> i32 {
    let sc = |v: i32| v * ui_scale;
    let f = font_scaled(if is_floor { FontKind::Sans14 } else { FontKind::Sans12 }, ui_scale);
    let tw = measure_text(f, text);
    let pw = tw + sc(16);
    let ph = sc(if is_floor { 26 } else { 22 });
    let r = Rect::new(x, y, pw, ph);
    fill_rounded_rect_alpha(rgba, dims, r, sc(6), bg, 246);
    stroke_rounded_rect(rgba, dims, r, sc(6), fg, border_w);
    let lh = font_line_height(f);
    draw_text(rgba, dims, f, x + sc(8), y + (ph - lh) / 2, text, fg);
    pw
}

#[allow(clippy::too_many_arguments)]
fn paint_button(
    rgba: &mut [[u8; 4]],
    dims: (usize, usize),
    rect: Rect,
    text: &str,
    active: bool,
    primary: bool,
    tok: ChampionshipTokens,
    cursor_px: Option<(i32, i32)>,
    border_w: i32,
    font: FontId,
    ui_scale: i32,
) {
    // High-contrast filled accent state for BOTH active toggle pills (Before/After/Units) AND primary CTAs
    // so Floor and High Contrast themes exceed 7:1 contrast unambiguously!
    let (fg, bg, border) =
        if primary || active { (tok.on_accent, tok.accent, tok.accent) } else { (tok.ink, tok.elevated, tok.rule) };
    paint_action_btn(rgba, dims, rect, text, fg, bg, border, cursor_px, border_w, font, ui_scale);
}

#[allow(clippy::too_many_arguments)]
fn paint_action_btn(
    rgba: &mut [[u8; 4]],
    dims: (usize, usize),
    rect: Rect,
    text: &str,
    fg: [u8; 4],
    bg: [u8; 4],
    border: [u8; 4],
    cursor_px: Option<(i32, i32)>,
    border_w: i32,
    font: FontId,
    ui_scale: i32,
) {
    let sc = |v: i32| v * ui_scale;
    let hovered = cursor_px.is_some_and(|(mx, my)| rect.contains(mx, my));
    fill_rounded_rect_alpha(rgba, dims, rect, sc(7), bg, 248);
    stroke_rounded_rect(rgba, dims, rect, sc(7), if hovered { fg } else { border }, border_w);
    let clipped = clip_to_width(font, text, (rect.w - sc(10)).max(sc(16)));
    let tw = measure_text(font, &clipped);
    let lh = font_line_height(font);
    draw_text(rgba, dims, font, rect.x + (rect.w - tw) / 2, rect.y + (rect.h - lh) / 2, &clipped, fg);
}

const fn unit_short(u: LengthUnit) -> &'static str {
    match u {
        LengthUnit::Mm => "mm",
        LengthUnit::Cm => "cm",
        LengthUnit::In => "in",
        LengthUnit::Ft => "ft",
        LengthUnit::M => "m",
        LengthUnit::Um => "µm",
        LengthUnit::Nm => "nm",
        LengthUnit::Thou => "thou",
    }
}

// ---------------------------------------------------------------- Vector Shapes & Blending

fn draw_fiducial_logo(
    rgba: &mut [[u8; 4]],
    dims: (usize, usize),
    x: i32,
    y: i32,
    size: i32,
    frame_col: [u8; 4],
    accent_col: [u8; 4],
) {
    let arm = (size / 3).max(4);
    let t = (size / 8).max(2);
    fill_rect(rgba, dims, Rect::new(x, y, arm, t), frame_col);
    fill_rect(rgba, dims, Rect::new(x, y, t, arm), frame_col);
    fill_rect(rgba, dims, Rect::new(x + size - arm, y, arm, t), frame_col);
    fill_rect(rgba, dims, Rect::new(x + size - t, y, t, arm), frame_col);
    fill_rect(rgba, dims, Rect::new(x, y + size - t, arm, t), frame_col);
    fill_rect(rgba, dims, Rect::new(x, y + size - arm, t, arm), frame_col);
    fill_rect(rgba, dims, Rect::new(x + size - arm, y + size - t, arm, t), frame_col);
    fill_rect(rgba, dims, Rect::new(x + size - t, y + size - arm, t, arm), frame_col);
    let cx = x + size / 2;
    let cy = y + size / 2;
    let r_out = (size * 5) / 18;
    let r_in = (r_out / 3).max(1);
    for dy in -r_out..=r_out {
        for dx in -r_out..=r_out {
            let m = dx.abs() + dy.abs();
            if m <= r_out && (dx.abs() > r_in || dy.abs() > r_in) {
                put_pixel(rgba, dims, cx + dx, cy + dy, accent_col);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_corner_reticle(
    rgba: &mut [[u8; 4]],
    dims: (usize, usize),
    cx: i32,
    cy: i32,
    half: i32,
    fg: [u8; 4],
    halo: [u8; 4],
    ui_scale: i32,
) {
    let arm = 7 * ui_scale;
    let t = 2 * ui_scale;
    let x0 = cx - half;
    let y0 = cy - half;
    let x1 = cx + half;
    let y1 = cy + half;
    let bars = [
        Rect::new(x0, y0, arm, t),
        Rect::new(x0, y0, t, arm),
        Rect::new(x1 - arm + 1, y0, arm, t),
        Rect::new(x1 - t + 1, y0, t, arm),
        Rect::new(x0, y1 - t + 1, arm, t),
        Rect::new(x0, y1 - arm + 1, t, arm),
        Rect::new(x1 - arm + 1, y1 - t + 1, arm, t),
        Rect::new(x1 - t + 1, y1 - arm + 1, t, arm),
    ];
    for b in bars {
        fill_rect(rgba, dims, Rect::new(b.x - ui_scale, b.y - ui_scale, b.w + 2 * ui_scale, b.h + 2 * ui_scale), halo);
    }
    for b in bars {
        fill_rect(rgba, dims, b, fg);
    }
}

fn draw_diamond(rgba: &mut [[u8; 4]], dims: (usize, usize), cx: i32, cy: i32, r: i32, col: [u8; 4]) {
    for dy in -r..=r {
        let span = r - dy.abs();
        for dx in -span..=span {
            put_pixel(rgba, dims, cx + dx, cy + dy, col);
        }
    }
}

fn draw_tri_up(rgba: &mut [[u8; 4]], dims: (usize, usize), cx: i32, cy: i32, r: i32, col: [u8; 4]) {
    let h = (r * 2).max(2);
    let top = cy - r;
    for row in 0..=h {
        let half = (row * r) / h.max(1);
        for dx in -half..=half {
            put_pixel(rgba, dims, cx + dx, top + row, col);
        }
    }
}

fn draw_tri_down(rgba: &mut [[u8; 4]], dims: (usize, usize), cx: i32, cy: i32, r: i32, col: [u8; 4]) {
    let h = (r * 2).max(2);
    let top = cy - r;
    for row in 0..=h {
        let half = ((h - row) * r) / h.max(1);
        for dx in -half..=half {
            put_pixel(rgba, dims, cx + dx, top + row, col);
        }
    }
}

fn draw_circle(rgba: &mut [[u8; 4]], dims: (usize, usize), cx: i32, cy: i32, r: i32, col: [u8; 4]) {
    let r2 = r * r;
    for dy in -r..=r {
        for dx in -r..=r {
            if dx * dx + dy * dy <= r2 {
                put_pixel(rgba, dims, cx + dx, cy + dy, col);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_line(rgba: &mut [[u8; 4]], dims: (usize, usize), x0: i32, y0: i32, x1: i32, y1: i32, col: [u8; 4], thick: i32) {
    let dx = (x1 - x0).abs();
    let dy = -(y1 - y0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    let mut x = x0;
    let mut y = y0;
    let half = thick / 2;
    loop {
        for oy in -half..=half {
            for ox in -half..=half {
                put_pixel(rgba, dims, x + ox, y + oy, col);
            }
        }
        if x == x1 && y == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x += sx;
        }
        if e2 <= dx {
            err += dx;
            y += sy;
        }
    }
}

fn put_pixel(rgba: &mut [[u8; 4]], dims: (usize, usize), x: i32, y: i32, col: [u8; 4]) {
    if x < 0 || y < 0 || x >= dims.0 as i32 || y >= dims.1 as i32 {
        return;
    }
    rgba[(y as usize) * dims.0 + (x as usize)] = col;
}

fn blend_pixel(rgba: &mut [[u8; 4]], dims: (usize, usize), x: i32, y: i32, col: [u8; 4], alpha: u8) {
    if alpha == 0 || x < 0 || y < 0 || x >= dims.0 as i32 || y >= dims.1 as i32 {
        return;
    }
    let idx = (y as usize) * dims.0 + (x as usize);
    if alpha == 255 {
        rgba[idx] = [col[0], col[1], col[2], 255];
        return;
    }
    let dst = rgba[idx];
    let a = u16::from(alpha);
    let inv = 255 - a;
    rgba[idx] = [
        ((u16::from(dst[0]) * inv + u16::from(col[0]) * a + 127) / 255) as u8,
        ((u16::from(dst[1]) * inv + u16::from(col[1]) * a + 127) / 255) as u8,
        ((u16::from(dst[2]) * inv + u16::from(col[2]) * a + 127) / 255) as u8,
        255,
    ];
}

fn fill_rect(rgba: &mut [[u8; 4]], dims: (usize, usize), r: Rect, col: [u8; 4]) {
    let x0 = r.x.max(0).min(dims.0 as i32) as usize;
    let y0 = r.y.max(0).min(dims.1 as i32) as usize;
    let x1 = (r.x + r.w).max(0).min(dims.0 as i32) as usize;
    let y1 = (r.y + r.h).max(0).min(dims.1 as i32) as usize;
    for y in y0..y1 {
        let row = y * dims.0;
        for px in &mut rgba[row + x0..row + x1] {
            *px = col;
        }
    }
}

fn fill_rect_alpha(rgba: &mut [[u8; 4]], dims: (usize, usize), r: Rect, col: [u8; 4], alpha: u8) {
    let x0 = r.x.max(0).min(dims.0 as i32);
    let y0 = r.y.max(0).min(dims.1 as i32);
    let x1 = (r.x + r.w).max(0).min(dims.0 as i32);
    let y1 = (r.y + r.h).max(0).min(dims.1 as i32);
    for y in y0..y1 {
        for x in x0..x1 {
            blend_pixel(rgba, dims, x, y, col, alpha);
        }
    }
}

fn stroke_rect(rgba: &mut [[u8; 4]], dims: (usize, usize), r: Rect, col: [u8; 4], w: i32) {
    fill_rect(rgba, dims, Rect::new(r.x, r.y, r.w, w), col);
    fill_rect(rgba, dims, Rect::new(r.x, r.y + r.h - w, r.w, w), col);
    fill_rect(rgba, dims, Rect::new(r.x, r.y, w, r.h), col);
    fill_rect(rgba, dims, Rect::new(r.x + r.w - w, r.y, w, r.h), col);
}

fn corner_inset(dy: i32, radius: i32) -> i32 {
    if radius <= 1 || dy >= radius {
        return 0;
    }
    let d = (radius as f32) - (dy as f32) - 0.5;
    let r = radius as f32;
    let dx = (r * r - d * d).max(0.0).sqrt();
    ((r - dx).floor() as i32).max(0)
}

fn fill_rounded_rect_alpha(rgba: &mut [[u8; 4]], dims: (usize, usize), r: Rect, radius: i32, col: [u8; 4], alpha: u8) {
    let rad = radius.min(r.w / 2).min(r.h / 2).max(0);
    for row in 0..r.h {
        let inset = if row < rad {
            corner_inset(row, rad)
        } else if row >= r.h - rad {
            corner_inset(r.h - 1 - row, rad)
        } else {
            0
        };
        let x0 = (r.x + inset).max(0);
        let x1 = (r.x + r.w - inset).min(dims.0 as i32);
        let py = r.y + row;
        if py < 0 || py >= dims.1 as i32 {
            continue;
        }
        for x in x0..x1 {
            blend_pixel(rgba, dims, x, py, col, alpha);
        }
    }
}

fn stroke_rounded_rect(rgba: &mut [[u8; 4]], dims: (usize, usize), r: Rect, radius: i32, col: [u8; 4], bw: i32) {
    let rad = radius.min(r.w / 2).min(r.h / 2).max(0);
    let t = bw.max(1);
    for row in 0..r.h {
        let inset = if row < rad {
            corner_inset(row, rad)
        } else if row >= r.h - rad {
            corner_inset(r.h - 1 - row, rad)
        } else {
            0
        };
        let py = r.y + row;
        if py < 0 || py >= dims.1 as i32 {
            continue;
        }
        let lx = r.x + inset;
        let rx = r.x + r.w - inset - 1;
        if row < t || row >= r.h - t {
            for x in lx..=rx {
                put_pixel(rgba, dims, x, py, col);
            }
        } else {
            let next_inset = if row < rad {
                corner_inset((row - 1).max(0), rad)
            } else if row >= r.h - rad {
                corner_inset((r.h - 1 - row).saturating_sub(1), rad)
            } else {
                inset
            };
            let span = (next_inset - inset).abs().max(t);
            for dx in 0..span {
                put_pixel(rgba, dims, lx + dx, py, col);
                put_pixel(rgba, dims, rx - dx, py, col);
            }
        }
    }
}

fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    (f32::from(a) * (1.0 - t) + f32::from(b) * t).round().clamp(0.0, 255.0) as u8
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn norm3(v: [f64; 3]) -> Option<[f64; 3]> {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    (l.is_finite() && l > 1e-12).then_some([v[0] / l, v[1] / l, v[2] / l])
}

// ---------------------------------------------------------------- Embedded Geist A8 Atlas (`MMA8`)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FontKind {
    Sans14 = 0,
    Mono13 = 1,
    Hero24 = 2,
    Sans12 = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FontId(usize);

fn font_scaled(kind: FontKind, ui_scale: i32) -> FontId {
    let base = kind as usize;
    if ui_scale >= 2 && atlas().fonts.len() >= 8 {
        FontId(base + 4)
    } else {
        FontId(base)
    }
}

fn font_line_height(id: FontId) -> i32 {
    atlas().fonts.get(id.0).map_or(16, |f| i32::from(f.line_h))
}

#[derive(Clone, Copy)]
struct BakedGlyph {
    cp: u32,
    adv: u8,
    ox: i8,
    oy: i8,
    w: u8,
    h: u8,
    data_off: usize,
}

struct BakedFont {
    line_h: u8,
    glyphs: Vec<BakedGlyph>,
}

struct BakedAtlas {
    fonts: Vec<BakedFont>,
    pixels_start: usize,
}

fn atlas() -> &'static BakedAtlas {
    static ATLAS: OnceLock<BakedAtlas> = OnceLock::new();
    ATLAS.get_or_init(|| parse_atlas(GEIST_ATLAS_BYTES))
}

fn parse_atlas(raw: &[u8]) -> BakedAtlas {
    if raw.len() < 5 || &raw[0..4] != b"MMA8" {
        return BakedAtlas { fonts: Vec::new(), pixels_start: raw.len() };
    }
    let num_fonts = raw[4] as usize;
    let mut cur = 5usize;
    let mut fonts = Vec::with_capacity(num_fonts);
    for _ in 0..num_fonts {
        if cur + 4 > raw.len() {
            break;
        }
        let line_h = raw[cur];
        let gcount = u16::from_le_bytes([raw[cur + 2], raw[cur + 3]]) as usize;
        cur += 4;
        let mut glyphs = Vec::with_capacity(gcount);
        for _ in 0..gcount {
            if cur + 13 > raw.len() {
                break;
            }
            let cp = u32::from_le_bytes([raw[cur], raw[cur + 1], raw[cur + 2], raw[cur + 3]]);
            let adv = raw[cur + 4];
            let ox = raw[cur + 5] as i8;
            let oy = raw[cur + 6] as i8;
            let gw = raw[cur + 7];
            let gh = raw[cur + 8];
            let data_off = u32::from_le_bytes([raw[cur + 9], raw[cur + 10], raw[cur + 11], raw[cur + 12]]) as usize;
            cur += 13;
            glyphs.push(BakedGlyph { cp, adv, ox, oy, w: gw, h: gh, data_off });
        }
        fonts.push(BakedFont { line_h, glyphs });
    }
    BakedAtlas { fonts, pixels_start: cur }
}

fn lookup_glyph(font: &BakedFont, ch: char) -> Option<&BakedGlyph> {
    let cp = ch as u32;
    if let Ok(idx) = font.glyphs.binary_search_by_key(&cp, |g| g.cp) {
        return font.glyphs.get(idx);
    }
    let fallback = match ch {
        '—' | '–' => '-',
        _ => '?',
    } as u32;
    font.glyphs.binary_search_by_key(&fallback, |g| g.cp).ok().and_then(|i| font.glyphs.get(i))
}

fn measure_text(font_id: FontId, text: &str) -> i32 {
    let a = atlas();
    let Some(font) = a.fonts.get(font_id.0) else {
        return (text.chars().count() as i32) * 8;
    };
    let mut width = 0i32;
    for ch in text.chars() {
        if let Some(g) = lookup_glyph(font, ch) {
            width += i32::from(g.adv);
        }
    }
    width
}

fn clip_to_width(font_id: FontId, text: &str, max_px: i32) -> String {
    if measure_text(font_id, text) <= max_px {
        return text.to_string();
    }
    let ell_w = measure_text(font_id, "…");
    let budget = (max_px - ell_w).max(0);
    let mut out = String::new();
    let mut acc = 0i32;
    let a = atlas();
    let Some(font) = a.fonts.get(font_id.0) else {
        return text.to_string();
    };
    for ch in text.chars() {
        let adv = lookup_glyph(font, ch).map_or(8, |g| i32::from(g.adv));
        if acc + adv > budget {
            break;
        }
        out.push(ch);
        acc += adv;
    }
    out.push('…');
    out
}

fn wrap_two_lines(font_id: FontId, text: &str, max_px: i32) -> Vec<String> {
    if measure_text(font_id, text) <= max_px {
        return vec![text.to_string()];
    }
    let mut line1 = String::new();
    let mut rest_words: Vec<&str> = Vec::new();
    let mut on_line2 = false;
    for word in text.split_whitespace() {
        if !on_line2 {
            let cand = if line1.is_empty() { word.to_string() } else { format!("{line1} {word}") };
            if measure_text(font_id, &cand) <= max_px || line1.is_empty() {
                line1 = cand;
            } else {
                on_line2 = true;
                rest_words.push(word);
            }
        } else {
            rest_words.push(word);
        }
    }
    if rest_words.is_empty() {
        vec![clip_to_width(font_id, &line1, max_px)]
    } else {
        let line2 = clip_to_width(font_id, &rest_words.join(" "), max_px);
        vec![clip_to_width(font_id, &line1, max_px), line2]
    }
}

fn draw_text(
    rgba: &mut [[u8; 4]],
    dims: (usize, usize),
    font_id: FontId,
    start_x: i32,
    start_y: i32,
    text: &str,
    col: [u8; 4],
) {
    let a = atlas();
    let Some(font) = a.fonts.get(font_id.0) else {
        return;
    };
    let blob = GEIST_ATLAS_BYTES.get(a.pixels_start..).unwrap_or(&[]);
    let mut cx = start_x;
    for ch in text.chars() {
        let Some(g) = lookup_glyph(font, ch) else {
            continue;
        };
        let gw = usize::from(g.w);
        let gh = usize::from(g.h);
        if gw > 0 && gh > 0 {
            let end = g.data_off.saturating_add(gw.saturating_mul(gh));
            if let Some(pixels) = blob.get(g.data_off..end) {
                for gy in 0..gh {
                    let py = start_y + i32::from(g.oy) + (gy as i32);
                    for gx in 0..gw {
                        let alpha = pixels[gy * gw + gx];
                        if alpha > 0 {
                            blend_pixel(rgba, dims, cx + i32::from(g.ox) + (gx as i32), py, col, alpha);
                        }
                    }
                }
            }
        }
        cx += i32::from(g.adv);
    }
}
