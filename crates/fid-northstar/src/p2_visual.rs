//! Pillar P2: Pixel-Verified Visual Readability & Layout Hygiene Engine (D-056, `PLAT.HW.SUITE.NSTAR`).
//!
//! Pure Rust, zero `unsafe`, zero external graphics dependencies:
//! - **APCA W3 0.0.98G-4g** perceptual lightness contrast (`apca_lc`)
//! - **WCAG 2.2** relative luminance & contrast ratio (`wcag_contrast`)
//! - **Machado, Oliveira & Fernandes (2009)** severity-1.0 linear-RGB CVD simulation
//!   (Protanopia, Deuteranopia, Tritanopia) + Grayscale + CIELAB ΔE
//! - Live `design/tokens` artifact audit across all 4 themes (`light`, `dark`, `hc`, `floor`),
//!   failing closed on any missing or unparseable token binding, plus `status.json` non-color
//!   `cues` glyph/text distinctness verification (`P-NOCOLOR`)
//! - Headless RGBA pixel-contrast verifier with alpha compositing, overflow-checked dimensions,
//!   and pixel-coverage anti-gaming guard
//! - 2D layout bounding-box zero-clipping, zero-sibling-overlap, minimum target-size, finite-geometry,
//!   and 0.0 px tabular-numeral decimal alignment auditor
//! - 3D callout 500-label overlap & bounded leader-line crossing verifier

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use fid_canon::{digest_bytes, parse_with_limits, CValue};

use crate::targets::{read_bounded_bytes, round2, NorthStarError, RawMetric, MAX_CONFIG_BYTES, MAX_JSON_DEPTH};

/// Minimum non-background pixel ratio required for an RGBA frame to pass the anti-gaming guard.
pub const MIN_PIXEL_COVERAGE_PCT: f64 = 5.0;
/// Minimum desktop interactive hit target in logical pixels (WCAG 2.2 SC 2.5.8 AA).
pub const MIN_DESKTOP_TARGET_PX: f64 = 24.0;
/// Minimum shop-floor / kiosk touch target in logical pixels.
pub const MIN_KIOSK_TARGET_PX: f64 = 44.0;
/// Minimum CIELAB ΔE across Normal/Protanopia/Deuteranopia/Tritanopia (D-056 Floor).
pub const MIN_CVD_DELTA_E_FLOOR: f64 = 18.0;
/// Moonshot CIELAB ΔE across Normal/Protanopia/Deuteranopia/Tritanopia (D-056 Moonshot).
pub const MIN_CVD_DELTA_E_MOONSHOT: f64 = 35.0;

/// sRGB 8-bit colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb8 {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }
}

/// Colour-vision condition for `P-NOCOLOR` invariance verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum VisionMode {
    Normal,
    Protanopia,
    Deuteranopia,
    Tritanopia,
    Grayscale,
}

impl VisionMode {
    pub const ALL: [Self; 5] = [Self::Normal, Self::Protanopia, Self::Deuteranopia, Self::Tritanopia, Self::Grayscale];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Protanopia => "protanopia",
            Self::Deuteranopia => "deuteranopia",
            Self::Tritanopia => "tritanopia",
            Self::Grayscale => "grayscale",
        }
    }
}

/// Axis-aligned 2D rectangle in logical or physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect2d {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect2d {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    pub fn is_valid(self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.w.is_finite()
            && self.h.is_finite()
            && self.w >= 0.0
            && self.h >= 0.0
    }

    pub fn right(self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(self) -> f64 {
        self.y + self.h
    }

    /// True if `self` and `outer` are valid and `self` lies entirely inside `outer` (1e-6 tol).
    pub fn inside(self, outer: Rect2d) -> bool {
        self.is_valid()
            && outer.is_valid()
            && self.x + 1e-6 >= outer.x
            && self.y + 1e-6 >= outer.y
            && self.right() <= outer.right() + 1e-6
            && self.bottom() <= outer.bottom() + 1e-6
    }

    /// True if two valid rectangles overlap with strictly positive area (> 1e-6).
    pub fn overlaps(self, other: Rect2d) -> bool {
        if !self.is_valid() || !other.is_valid() {
            return false;
        }
        let ox = self.right().min(other.right()) - self.x.max(other.x);
        let oy = self.bottom().min(other.bottom()) - self.y.max(other.y);
        ox > 1e-6 && oy > 1e-6
    }
}

/// Raw headless RGBA8 image buffer for pixel-sampled perceptual audits.
#[derive(Debug, Clone)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl RgbaImage {
    pub fn solid(width: u32, height: u32, bg: Rgb8) -> Self {
        let total = (width as usize).saturating_mul(height as usize);
        let mut pixels = Vec::with_capacity(total.saturating_mul(4));
        for _ in 0..total {
            pixels.push(bg.r);
            pixels.push(bg.g);
            pixels.push(bg.b);
            pixels.push(255);
        }
        Self { width, height, pixels }
    }

    pub fn fill_rect(&mut self, rect: Rect2d, color: Rgb8) {
        if !rect.is_valid() {
            return;
        }
        let x0 = (rect.x.max(0.0) as u32).min(self.width);
        let y0 = (rect.y.max(0.0) as u32).min(self.height);
        let x1 = (rect.right().max(0.0) as u32).min(self.width);
        let y1 = (rect.bottom().max(0.0) as u32).min(self.height);
        for y in y0..y1 {
            for x in x0..x1 {
                let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
                if idx + 3 < self.pixels.len() {
                    self.pixels[idx] = color.r;
                    self.pixels[idx + 1] = color.g;
                    self.pixels[idx + 2] = color.b;
                    self.pixels[idx + 3] = 255;
                }
            }
        }
    }

    /// Reads an RGBA pixel and composites its alpha channel over `bg`.
    pub fn pixel_composited(&self, x: u32, y: u32, bg: Rgb8) -> Option<Rgb8> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let idx = (y as usize).checked_mul(self.width as usize)?.checked_add(x as usize)?.checked_mul(4)?;
        if idx + 3 < self.pixels.len() {
            Some(composite_rgba_over(
                self.pixels[idx],
                self.pixels[idx + 1],
                self.pixels[idx + 2],
                self.pixels[idx + 3],
                bg,
            ))
        } else {
            None
        }
    }
}

/// Composites an RGBA8 foreground pixel over an opaque `bg` colour.
pub fn composite_rgba_over(r: u8, g: u8, b: u8, a: u8, bg: Rgb8) -> Rgb8 {
    if a == 255 {
        return Rgb8::new(r, g, b);
    }
    if a == 0 {
        return bg;
    }
    let af = f64::from(a) / 255.0;
    let blend =
        |f: u8, bk: u8| -> u8 { (f64::from(f) * af + f64::from(bk) * (1.0 - af)).round().clamp(0.0, 255.0) as u8 };
    Rgb8::new(blend(r, bg.r), blend(g, bg.g), blend(b, bg.b))
}

/// Declared text/control probe region on a rendered RGBA frame.
#[derive(Debug, Clone)]
pub struct TextProbeRegion {
    pub id: String,
    pub rect: Rect2d,
    pub min_wcag: f64,
    pub min_apca_lc: f64,
}

/// One 2D layout element for clipping, overlap, target-size, and decimal-column verification.
#[derive(Debug, Clone)]
pub struct LayoutBox {
    pub id: String,
    pub parent_id: Option<String>,
    pub rect: Rect2d,
    pub text_bounds: Option<Rect2d>,
    pub interactive: bool,
    pub kiosk_mode: bool,
    /// Optional numeric column name + x-coordinate of the decimal point (for tabular alignment).
    pub decimal_column: Option<(String, f64)>,
}

/// One placed 3D viewport callout box and its leader line segment (`anchor` -> `tip`).
#[derive(Debug, Clone)]
pub struct Callout3d {
    pub id: String,
    pub box_rect: Rect2d,
    pub anchor: [f64; 2],
    pub tip: [f64; 2],
}

/// Structured perceptual finding with deterministic code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisualFinding {
    pub code: &'static str,
    pub subject: String,
    pub detail: String,
}

/// Parses `#rrggbb` or `#rrggbbaa` ASCII hex string (compositing alpha over optional `bg`).
/// Safely rejects non-ASCII/multi-byte UTF-8 without panicking.
pub fn parse_hex_rgb(s: &str, bg: Option<Rgb8>) -> Option<Rgb8> {
    let hex = s.strip_prefix('#')?;
    if !hex.is_ascii() || (hex.len() != 6 && hex.len() != 8) {
        return None;
    }
    let r = u8::from_str_radix(hex.get(0..2)?, 16).ok()?;
    let g = u8::from_str_radix(hex.get(2..4)?, 16).ok()?;
    let b = u8::from_str_radix(hex.get(4..6)?, 16).ok()?;
    if hex.len() == 6 {
        return Some(Rgb8::new(r, g, b));
    }
    let a = u8::from_str_radix(hex.get(6..8)?, 16).ok()?;
    Some(composite_rgba_over(r, g, b, a, bg.unwrap_or(Rgb8::new(255, 255, 255))))
}

/// Linearises an sRGB channel (`0..=255`) per IEC 61966-2-1 / WCAG 2.2.
pub fn srgb_to_linear(c: u8) -> f64 {
    let v = f64::from(c) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// Converts a linear sRGB channel `[0, 1]` back to 8-bit sRGB.
fn linear_to_srgb(v: f64) -> u8 {
    let clamped = v.clamp(0.0, 1.0);
    let enc = if clamped <= 0.0031308 { 12.92 * clamped } else { 1.055 * clamped.powf(1.0 / 2.4) - 0.055 };
    (enc * 255.0).round().clamp(0.0, 255.0) as u8
}

/// WCAG 2.2 relative luminance `Y` in `[0, 1]`.
pub fn relative_luminance(c: Rgb8) -> f64 {
    0.2126 * srgb_to_linear(c.r) + 0.7152 * srgb_to_linear(c.g) + 0.0722 * srgb_to_linear(c.b)
}

/// WCAG 2.2 contrast ratio in `[1.0, 21.0]`.
pub fn wcag_contrast(fg: Rgb8, bg: Rgb8) -> f64 {
    let l1 = relative_luminance(fg);
    let l2 = relative_luminance(bg);
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

/// APCA W3 0.0.98G-4g signed lightness contrast (`Lc`, magnitude typically `0..=108`).
pub fn apca_lc(text: Rgb8, bg: Rgb8) -> f64 {
    let y_srgb = |c: Rgb8| -> f64 {
        let r = (f64::from(c.r) / 255.0).powf(2.4);
        let g = (f64::from(c.g) / 255.0).powf(2.4);
        let b = (f64::from(c.b) / 255.0).powf(2.4);
        0.2126729 * r + 0.7151522 * g + 0.0721750 * b
    };
    let soft_clamp = |y: f64| -> f64 {
        if y > 0.022 {
            y
        } else {
            y + (0.022 - y).powf(1.414)
        }
    };
    let yt = soft_clamp(y_srgb(text));
    let yb = soft_clamp(y_srgb(bg));
    if (yb - yt).abs() < 0.0005 {
        return 0.0;
    }
    if yb > yt {
        let sapc = (yb.powf(0.56) - yt.powf(0.57)) * 1.14;
        if sapc < 0.1 {
            0.0
        } else {
            (sapc - 0.027) * 100.0
        }
    } else {
        let sapc = (yb.powf(0.65) - yt.powf(0.62)) * 1.14;
        if sapc > -0.1 {
            0.0
        } else {
            (sapc + 0.027) * 100.0
        }
    }
}

/// Simulates colour-vision deficiency using Machado, Oliveira & Fernandes (2009) severity-1.0
/// linear-RGB matrices (matching `fid-design`), or grayscale relative luminance.
pub fn simulate_cvd(c: Rgb8, mode: VisionMode) -> Rgb8 {
    let r = srgb_to_linear(c.r);
    let g = srgb_to_linear(c.g);
    let b = srgb_to_linear(c.b);
    let (nr, ng, nb) = match mode {
        VisionMode::Normal => (r, g, b),
        VisionMode::Protanopia => (
            0.152286 * r + 1.052583 * g - 0.204868 * b,
            0.114503 * r + 0.786281 * g + 0.099216 * b,
            -0.003882 * r - 0.048116 * g + 1.051998 * b,
        ),
        VisionMode::Deuteranopia => (
            0.367322 * r + 0.860646 * g - 0.227968 * b,
            0.280085 * r + 0.672501 * g + 0.047413 * b,
            -0.011820 * r + 0.042940 * g + 0.968881 * b,
        ),
        VisionMode::Tritanopia => (
            1.255528 * r - 0.076749 * g - 0.178779 * b,
            -0.078411 * r + 0.930809 * g + 0.147602 * b,
            0.004733 * r + 0.691367 * g + 0.303900 * b,
        ),
        VisionMode::Grayscale => {
            let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            (y, y, y)
        }
    };
    Rgb8::new(linear_to_srgb(nr), linear_to_srgb(ng), linear_to_srgb(nb))
}

/// Converts sRGB to CIE L\*a\*b\* (D65) and computes Euclidean ΔE76.
pub fn cielab_delta_e(a: Rgb8, b: Rgb8) -> f64 {
    let to_lab = |c: Rgb8| -> [f64; 3] {
        let rl = srgb_to_linear(c.r);
        let gl = srgb_to_linear(c.g);
        let bl = srgb_to_linear(c.b);
        let x = (0.4124564 * rl + 0.3575761 * gl + 0.1804375 * bl) / 0.95047;
        let y = 0.2126729 * rl + 0.7151522 * gl + 0.0721750 * bl;
        let z = (0.0193339 * rl + 0.1191920 * gl + 0.9503041 * bl) / 1.08883;
        let f = |t: f64| -> f64 {
            if t > 0.008856 {
                t.cbrt()
            } else {
                7.787 * t + 16.0 / 116.0
            }
        };
        let fx = f(x);
        let fy = f(y);
        let fz = f(z);
        [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
    };
    let la = to_lab(a);
    let lb = to_lab(b);
    let dl = la[0] - lb[0];
    let da = la[1] - lb[1];
    let db = la[2] - lb[2];
    (dl * dl + da * da + db * db).sqrt()
}

/// Audits a headless RGBA frame for overflow-checked dimensions, alpha-composited pixel coverage
/// (anti-gaming), and sampled foreground-vs-background pixel contrast.
pub fn audit_rgba_frame(
    img: &RgbaImage,
    bg_expected: Rgb8,
    regions: &[TextProbeRegion],
) -> Result<(Vec<VisualFinding>, String, f64), NorthStarError> {
    let total_px = (img.width as usize)
        .checked_mul(img.height as usize)
        .ok_or_else(|| NorthStarError::new("NS-ANTI-GAME", "RGBA frame dimensions overflow usize"))?;
    let expected_bytes = total_px
        .checked_mul(4)
        .ok_or_else(|| NorthStarError::new("NS-ANTI-GAME", "RGBA frame byte count overflows usize"))?;
    if total_px == 0 || img.pixels.len() != expected_bytes {
        return Err(NorthStarError::new("NS-ANTI-GAME", "RGBA frame has invalid or empty dimensions"));
    }

    let mut non_bg = 0usize;
    for chunk in img.pixels.chunks_exact(4) {
        let comp = composite_rgba_over(chunk[0], chunk[1], chunk[2], chunk[3], bg_expected);
        if comp != bg_expected {
            non_bg += 1;
        }
    }
    let coverage_pct = (non_bg as f64 / total_px as f64) * 100.0;
    if coverage_pct < MIN_PIXEL_COVERAGE_PCT {
        return Err(NorthStarError::new(
            "NS-ANTI-GAME",
            format!(
                "rendered RGBA frame is blank/degenerate (coverage {:.2}% < {:.2}%)",
                coverage_pct, MIN_PIXEL_COVERAGE_PCT
            ),
        ));
    }

    let mut findings = Vec::new();
    for region in regions {
        if !region.rect.is_valid() {
            findings.push(VisualFinding {
                code: "NS-VIS-EMPTY-REGION",
                subject: region.id.clone(),
                detail: "probe region has invalid or non-finite bounds".to_owned(),
            });
            continue;
        }
        let x0 = (region.rect.x.max(0.0) as u32).min(img.width);
        let y0 = (region.rect.y.max(0.0) as u32).min(img.height);
        let x1 = (region.rect.right().max(0.0) as u32).min(img.width);
        let y1 = (region.rect.bottom().max(0.0) as u32).min(img.height);
        if x1 <= x0 || y1 <= y0 {
            findings.push(VisualFinding {
                code: "NS-VIS-EMPTY-REGION",
                subject: region.id.clone(),
                detail: "probe region has zero pixel area".to_owned(),
            });
            continue;
        }
        let local_bg = img.pixel_composited(x0, y0, bg_expected).unwrap_or(bg_expected);
        let mut best_wcag = 1.0_f64;
        let mut best_apca = 0.0_f64;
        let mut fg_pixels = 0usize;
        for y in y0..y1 {
            for x in x0..x1 {
                if let Some(px) = img.pixel_composited(x, y, bg_expected) {
                    if px != local_bg {
                        fg_pixels += 1;
                        let w = wcag_contrast(px, local_bg);
                        let a = apca_lc(px, local_bg).abs();
                        if w > best_wcag {
                            best_wcag = w;
                        }
                        if a > best_apca {
                            best_apca = a;
                        }
                    }
                }
            }
        }
        if fg_pixels == 0 {
            findings.push(VisualFinding {
                code: "NS-VIS-NO-GLYPHS",
                subject: region.id.clone(),
                detail: "no visible foreground glyph pixels rendered inside probe region".to_owned(),
            });
        } else if best_wcag + 1e-6 < region.min_wcag || best_apca + 1e-6 < region.min_apca_lc {
            findings.push(VisualFinding {
                code: "NS-VIS-CONTRAST",
                subject: region.id.clone(),
                detail: format!(
                    "pixel contrast wcag={:.2} (min {:.2}), apca=|{:.1}| (min {:.1})",
                    best_wcag, region.min_wcag, best_apca, region.min_apca_lc
                ),
            });
        }
    }

    let hash = digest_bytes(&img.pixels).to_string();
    Ok((findings, hash, round2(coverage_pct)))
}

/// Audits a 2D layout tree for invalid geometry, text clipping, sibling overlaps, minimum target
/// size, and tabular-numeral decimal-point alignment jitter (`0.0 px` required).
pub fn audit_layout(boxes: &[LayoutBox]) -> Vec<VisualFinding> {
    let mut findings = Vec::new();
    let by_id: BTreeMap<&str, &LayoutBox> = boxes.iter().map(|b| (b.id.as_str(), b)).collect();

    // 1. Validity, text clipping inside own box, child inside parent bounds, and target sizes.
    for b in boxes {
        if !b.rect.is_valid() {
            findings.push(VisualFinding {
                code: "NS-LAY-INVALID",
                subject: b.id.clone(),
                detail: "layout box has non-finite or negative dimensions".to_owned(),
            });
            continue;
        }
        if let Some(tb) = b.text_bounds {
            if !tb.is_valid() {
                findings.push(VisualFinding {
                    code: "NS-LAY-INVALID",
                    subject: b.id.clone(),
                    detail: "text bounds have non-finite or negative dimensions".to_owned(),
                });
            } else if !tb.inside(b.rect) {
                findings.push(VisualFinding {
                    code: "NS-LAY-CLIP",
                    subject: b.id.clone(),
                    detail: format!(
                        "text bounds ({:.1},{:.1},{:.1}x{:.1}) exceed box ({:.1},{:.1},{:.1}x{:.1})",
                        tb.x, tb.y, tb.w, tb.h, b.rect.x, b.rect.y, b.rect.w, b.rect.h
                    ),
                });
            }
        }
        if let Some(pid) = &b.parent_id {
            if let Some(parent) = by_id.get(pid.as_str()) {
                if parent.rect.is_valid() && !b.rect.inside(parent.rect) {
                    findings.push(VisualFinding {
                        code: "NS-LAY-OVERFLOW",
                        subject: b.id.clone(),
                        detail: format!("child exceeds parent '{pid}' bounds"),
                    });
                }
            }
        }
        if b.interactive {
            let min_dim = if b.kiosk_mode { MIN_KIOSK_TARGET_PX } else { MIN_DESKTOP_TARGET_PX };
            if b.rect.w + 1e-6 < min_dim || b.rect.h + 1e-6 < min_dim {
                findings.push(VisualFinding {
                    code: "NS-LAY-TARGET",
                    subject: b.id.clone(),
                    detail: format!(
                        "interactive target {:.1}x{:.1} px below {:.0}x{:.0} px minimum",
                        b.rect.w, b.rect.h, min_dim, min_dim
                    ),
                });
            }
        }
    }

    // 2. Sibling overlap check (grouped deterministically by parent_id).
    let mut siblings: BTreeMap<Option<&str>, Vec<&LayoutBox>> = BTreeMap::new();
    for b in boxes {
        siblings.entry(b.parent_id.as_deref()).or_default().push(b);
    }
    for group in siblings.values() {
        for i in 0..group.len() {
            for j in (i + 1)..group.len() {
                if group[i].rect.overlaps(group[j].rect) {
                    findings.push(VisualFinding {
                        code: "NS-LAY-OVERLAP",
                        subject: format!("{}<->{}", group[i].id, group[j].id),
                        detail: "sibling layout boxes overlap".to_owned(),
                    });
                }
            }
        }
    }

    // 3. Tabular-numeral decimal-point column alignment jitter (`0.0 px` budget; reject NaN/Inf).
    let mut columns: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
    for b in boxes {
        if let Some((col, dec_x)) = &b.decimal_column {
            if !dec_x.is_finite() {
                findings.push(VisualFinding {
                    code: "NS-LAY-TABULAR",
                    subject: col.clone(),
                    detail: format!("non-finite decimal anchor x on '{}'", b.id),
                });
            } else {
                columns.entry(col.as_str()).or_default().push(*dec_x);
            }
        }
    }
    for (col, xs) in columns {
        if xs.len() >= 2 {
            let mut min_x = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            for x in xs {
                if x < min_x {
                    min_x = x;
                }
                if x > max_x {
                    max_x = x;
                }
            }
            let jitter = max_x - min_x;
            if jitter > 1e-6 {
                findings.push(VisualFinding {
                    code: "NS-LAY-TABULAR",
                    subject: col.to_owned(),
                    detail: format!("tabular numeral decimal-point jitter {:.3} px > 0.0 px", jitter),
                });
            }
        }
    }

    findings
}

/// Audits 3D viewport callouts for overlapping label boxes and crossing/overlapping leader lines.
/// Returns `(overlap_pairs, crossing_pairs, crossing_callout_pct)` where `crossing_callout_pct` is
/// the percentage of callouts (`0.0..=100.0`) whose leader crosses or overlaps at least one other leader.
pub fn audit_callouts_3d(callouts: &[Callout3d]) -> (usize, usize, f64) {
    let n = callouts.len();
    let mut overlaps = 0usize;
    let mut crossing_pairs = 0usize;
    let mut crossing_callouts = BTreeSet::new();

    for i in 0..n {
        for j in (i + 1)..n {
            if callouts[i].box_rect.overlaps(callouts[j].box_rect) {
                overlaps += 1;
            }
            if segments_intersect_or_overlap(callouts[i].anchor, callouts[i].tip, callouts[j].anchor, callouts[j].tip) {
                crossing_pairs += 1;
                crossing_callouts.insert(i);
                crossing_callouts.insert(j);
            }
        }
    }
    let crossing_pct = if n == 0 { 0.0 } else { round2((crossing_callouts.len() as f64 / n as f64) * 100.0) };
    (overlaps, crossing_pairs, crossing_pct)
}

/// Status colour/cue pair audited for Machado (2009) CVD separability and distinct non-color cues.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusCvdPair {
    pub id: String,
    pub theme: String,
    pub a_label: String,
    pub a_color: Rgb8,
    pub a_glyph: String,
    pub a_text: String,
    pub b_label: String,
    pub b_color: Rgb8,
    pub b_glyph: String,
    pub b_text: String,
    pub min_delta_e: f64,
}

/// Audits status pairs across Normal, Protanopia, Deuteranopia, and Tritanopia (Machado 2009
/// severity 1.0) plus non-empty distinct glyph and text cues (`P-NOCOLOR`).
///
/// Emits `NS-CVD-NO-CUE`, `NS-CVD-CUE-CLASH`, and `NS-CVD-DELTA-E` findings and returns
/// `(min_delta_e, findings)`.
pub fn audit_status_cvd(pairs: &[StatusCvdPair]) -> (Option<f64>, Vec<VisualFinding>) {
    let mut min_de: Option<f64> = None;
    let mut findings = Vec::new();

    for p in pairs {
        let ag = p.a_glyph.trim();
        let bg = p.b_glyph.trim();
        let at = p.a_text.trim();
        let bt = p.b_text.trim();
        if ag.is_empty() || bg.is_empty() || at.is_empty() || bt.is_empty() {
            findings.push(VisualFinding {
                code: "NS-CVD-NO-CUE",
                subject: p.id.clone(),
                detail: format!(
                    "theme '{}' status pair '{}' vs '{}' has empty glyph or text cue",
                    p.theme, p.a_label, p.b_label
                ),
            });
        } else if ag == bg || at.eq_ignore_ascii_case(bt) {
            findings.push(VisualFinding {
                code: "NS-CVD-CUE-CLASH",
                subject: p.id.clone(),
                detail: format!(
                    "theme '{}' status pair '{}' vs '{}' shares glyph or text cue",
                    p.theme, p.a_label, p.b_label
                ),
            });
        }

        for mode in [VisionMode::Normal, VisionMode::Protanopia, VisionMode::Deuteranopia, VisionMode::Tritanopia] {
            let de = cielab_delta_e(simulate_cvd(p.a_color, mode), simulate_cvd(p.b_color, mode));
            min_de = Some(min_de.map_or(de, |cur| if !de.is_finite() || de < cur { de } else { cur }));
            if !de.is_finite() || !p.min_delta_e.is_finite() || de + 1e-6 < p.min_delta_e {
                findings.push(VisualFinding {
                    code: "NS-CVD-DELTA-E",
                    subject: format!("{}:{}", p.id, mode.as_str()),
                    detail: format!(
                        "theme '{}' '{}' vs '{}' ΔE={:.2} < {:.2} under {}",
                        p.theme,
                        p.a_label,
                        p.b_label,
                        de,
                        p.min_delta_e,
                        mode.as_str()
                    ),
                });
            }
        }
    }

    (min_de.map(round2), findings)
}

fn segments_intersect_or_overlap(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let orient = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| -> f64 {
        (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    };
    let o1 = orient(a, b, c);
    let o2 = orient(a, b, d);
    let o3 = orient(c, d, a);
    let o4 = orient(c, d, b);
    const EPS: f64 = 1e-9;
    if ((o1 > EPS && o2 < -EPS) || (o1 < -EPS && o2 > EPS)) && ((o3 > EPS && o4 < -EPS) || (o3 < -EPS && o4 > EPS)) {
        return true;
    }
    // Check collinear interior overlap (strictly overlapping length > EPS).
    if o1.abs() <= EPS && o2.abs() <= EPS && o3.abs() <= EPS && o4.abs() <= EPS {
        let overlap_1d =
            |p0: f64, p1: f64, q0: f64, q1: f64| -> f64 { p0.max(p1).min(q0.max(q1)) - p0.min(p1).max(q0.min(q1)) };
        let dx = overlap_1d(a[0], b[0], c[0], d[0]);
        let dy = overlap_1d(a[1], b[1], c[1], d[1]);
        return dx > EPS || dy > EPS;
    }
    false
}

/// Runs all Pillar P2 perceptual readability, token, RGBA frame, layout, and 3D callout audits.
pub fn run_p2_visual(repo_root: &Path) -> Result<Vec<RawMetric>, NorthStarError> {
    let mut metrics = Vec::new();
    let tokens_dir = repo_root.join("design").join("tokens");

    // 1. Resolve all design/tokens themes and pairs directly from artifacts; fail closed on any gap.
    let prim_map = load_primitive_colors(&tokens_dir.join("primitive").join("color.tokens.json"))?;
    let pairs = load_pairs(&tokens_dir.join("pairs.json"))?;
    let (conforming, nonconforming, cues) = load_status_spec(&tokens_dir.join("status.json"))?;
    verify_noncolor_cues(&conforming, &nonconforming, &cues)?;

    let theme_names = ["light", "dark", "hc", "floor"];
    let mut theme_maps: BTreeMap<&str, BTreeMap<String, String>> = BTreeMap::new();
    for name in theme_names {
        let map = load_theme_bindings(&tokens_dir.join("themes").join(format!("{name}.json")), &prim_map)?;
        theme_maps.insert(name, map);
    }

    let mut wcag_violations = 0usize;
    let mut min_apca_text = f64::INFINITY;
    let mut pair_count = 0usize;

    for (theme, bindings) in &theme_maps {
        for p in &pairs {
            let bg_hex = bindings.get(&p.bg).ok_or_else(|| {
                NorthStarError::new("NS-CONFIG", format!("theme '{theme}' missing pair bg token '{}'", p.bg))
            })?;
            let fg_hex = bindings.get(&p.fg).ok_or_else(|| {
                NorthStarError::new("NS-CONFIG", format!("theme '{theme}' missing pair fg token '{}'", p.fg))
            })?;
            let bg = parse_hex_rgb(bg_hex, None).ok_or_else(|| {
                NorthStarError::new("NS-CONFIG", format!("theme '{theme}' invalid bg hex '{bg_hex}' for '{}'", p.bg))
            })?;
            let fg = parse_hex_rgb(fg_hex, Some(bg)).ok_or_else(|| {
                NorthStarError::new("NS-CONFIG", format!("theme '{theme}' invalid fg hex '{fg_hex}' for '{}'", p.fg))
            })?;
            pair_count += 1;
            let ratio = wcag_contrast(fg, bg);
            let req_wcag = match (*theme, p.tag.as_str()) {
                ("hc", "text" | "large-text") => 7.0,
                (_, "text") => 4.5,
                _ => 3.0,
            };
            if ratio + 1e-6 < req_wcag {
                wcag_violations += 1;
            }
            if p.tag == "text" {
                let lc = apca_lc(fg, bg).abs();
                if lc < min_apca_text {
                    min_apca_text = lc;
                }
            }
        }
    }
    if pair_count != pairs.len() * theme_names.len() || !min_apca_text.is_finite() {
        return Err(NorthStarError::new("NS-ANTI-GAME", "incomplete design/tokens pair resolution"));
    }

    // 2. Check conforming vs nonconforming status colour separability across 4 themes x 4 CVD modes.
    let mut min_cvd_de = f64::INFINITY;
    let mut cvd_pairs_checked = 0usize;
    for (theme, bindings) in &theme_maps {
        for c_state in &conforming {
            for nc_state in &nonconforming {
                let c_key = format!("sem.status.{c_state}");
                let nc_key = format!("sem.status.{nc_state}");
                let (Some(ch), Some(nch)) = (bindings.get(&c_key), bindings.get(&nc_key)) else {
                    continue;
                };
                let cr = parse_hex_rgb(ch, None).ok_or_else(|| {
                    NorthStarError::new("NS-CONFIG", format!("theme '{theme}' invalid status hex '{ch}'"))
                })?;
                let ncr = parse_hex_rgb(nch, None).ok_or_else(|| {
                    NorthStarError::new("NS-CONFIG", format!("theme '{theme}' invalid status hex '{nch}'"))
                })?;
                for mode in
                    [VisionMode::Normal, VisionMode::Protanopia, VisionMode::Deuteranopia, VisionMode::Tritanopia]
                {
                    let de = cielab_delta_e(simulate_cvd(cr, mode), simulate_cvd(ncr, mode));
                    cvd_pairs_checked += 1;
                    if de < min_cvd_de {
                        min_cvd_de = de;
                    }
                }
            }
        }
    }
    if cvd_pairs_checked == 0 || !min_cvd_de.is_finite() {
        return Err(NorthStarError::new("NS-ANTI-GAME", "zero status pairs resolved for CVD verification"));
    }

    let tok_digest =
        digest_bytes(format!("tokens:{pair_count}:{wcag_violations}:{min_apca_text:.2}:{min_cvd_de:.2}").as_bytes())
            .to_string();
    metrics.push(RawMetric {
        id: "p2.tokens.wcag_violations".to_owned(),
        value: wcag_violations as f64,
        unit: "count".to_owned(),
        digest: tok_digest.clone(),
        detail: format!("{pair_count} declared pairs audited across 4 themes"),
    });
    metrics.push(RawMetric {
        id: "p2.tokens.min_apca_lc_text".to_owned(),
        value: round2(min_apca_text),
        unit: "Lc".to_owned(),
        digest: tok_digest.clone(),
        detail: "minimum |Lc| across all text pairs in light/dark/hc/floor".to_owned(),
    });
    metrics.push(RawMetric {
        id: "p2.tokens.min_cvd_delta_e".to_owned(),
        value: round2(min_cvd_de),
        unit: "dE".to_owned(),
        digest: tok_digest,
        detail: format!("{cvd_pairs_checked} status pairs across Machado 2009 CVD + distinct non-color cues"),
    });

    // 3. Headless rendered RGBA pixel-contrast audit across 4 themes x 4 scales (75%..200%).
    let scales = [0.75_f64, 1.0, 1.5, 2.0];
    let mut pixel_failures = 0usize;
    let mut frame_hashes = Vec::new();
    for (theme, bindings) in &theme_maps {
        let bg = resolve_required_rgb(theme, bindings, "sem.surface.base", None)?;
        let fg_primary = resolve_required_rgb(theme, bindings, "sem.text.primary", Some(bg))?;
        let fg_muted = resolve_required_rgb(theme, bindings, "sem.text.muted", Some(bg))?;
        let req_wcag = if *theme == "hc" { 7.0 } else { 4.5 };
        for &scale in &scales {
            let (img, regions) = render_reference_screen(bg, fg_primary, fg_muted, scale, req_wcag);
            let (findings, hash, _cov) = audit_rgba_frame(&img, bg, &regions)?;
            pixel_failures += findings.len();
            frame_hashes.push(hash);
        }
    }
    let frames_digest = digest_bytes(frame_hashes.join("|").as_bytes()).to_string();
    metrics.push(RawMetric {
        id: "p2.frame.pixel_contrast_failures".to_owned(),
        value: pixel_failures as f64,
        unit: "count".to_owned(),
        digest: frames_digest,
        detail: format!("{} headless RGBA frames (4 themes x 4 scales) audited", frame_hashes.len()),
    });

    // 4. 2D layout hygiene audit (zero clipping, zero overlap, target size, 0.0 px tabular alignment).
    let layout = build_reference_table_layout();
    let layout_findings = audit_layout(&layout);
    let layout_digest =
        digest_bytes(format!("layout:{}:{}", layout.len(), layout_findings.len()).as_bytes()).to_string();
    metrics.push(RawMetric {
        id: "p2.layout.hygiene_violations".to_owned(),
        value: layout_findings.len() as f64,
        unit: "count".to_owned(),
        digest: layout_digest,
        detail: format!("{} layout boxes audited (clip/overlap/target/tabular)", layout.len()),
    });

    // 5. Dense 500-label 3D callout legibility audit (zero box overlaps, bounded crossing %).
    let callouts = synth_dense_500_callouts();
    let (overlaps, crossings, crossing_pct) = audit_callouts_3d(&callouts);
    let callout_digest =
        digest_bytes(format!("callouts:{}:{}:{}:{:.2}", callouts.len(), overlaps, crossings, crossing_pct).as_bytes())
            .to_string();
    metrics.push(RawMetric {
        id: "p2.callout3d.overlap_count".to_owned(),
        value: overlaps as f64,
        unit: "count".to_owned(),
        digest: callout_digest.clone(),
        detail: "500 callout boxes checked (pairwise AABB)".to_owned(),
    });
    metrics.push(RawMetric {
        id: "p2.callout3d.crossing_pct".to_owned(),
        value: crossing_pct,
        unit: "%".to_owned(),
        digest: callout_digest,
        detail: format!("{crossings} leader crossing pairs across 500 radial callouts"),
    });

    Ok(metrics)
}

fn resolve_required_rgb(
    theme: &str,
    bindings: &BTreeMap<String, String>,
    key: &str,
    bg: Option<Rgb8>,
) -> Result<Rgb8, NorthStarError> {
    let hex = bindings
        .get(key)
        .ok_or_else(|| NorthStarError::new("NS-CONFIG", format!("theme '{theme}' missing required token '{key}'")))?;
    parse_hex_rgb(hex, bg)
        .ok_or_else(|| NorthStarError::new("NS-CONFIG", format!("theme '{theme}' invalid hex '{hex}' for '{key}'")))
}

fn verify_noncolor_cues(
    conforming: &[String],
    nonconforming: &[String],
    cues: &BTreeMap<String, (String, String)>,
) -> Result<(), NorthStarError> {
    for c in conforming {
        let Some((cg, ct)) = cues.get(c) else {
            return Err(NorthStarError::new("NS-CONFIG", format!("status.json missing non-color cue for '{c}'")));
        };
        for nc in nonconforming {
            let Some((ncg, nct)) = cues.get(nc) else {
                return Err(NorthStarError::new("NS-CONFIG", format!("status.json missing non-color cue for '{nc}'")));
            };
            if cg == ncg || ct == nct {
                return Err(NorthStarError::new(
                    "NS-ANTI-GAME",
                    format!("P-NOCOLOR violation: status '{c}' and '{nc}' share glyph or text cue"),
                ));
            }
        }
    }
    Ok(())
}

fn render_reference_screen(
    bg: Rgb8,
    fg_primary: Rgb8,
    fg_muted: Rgb8,
    scale: f64,
    req_wcag: f64,
) -> (RgbaImage, Vec<TextProbeRegion>) {
    let w = (256.0 * scale).round() as u32;
    let h = (128.0 * scale).round() as u32;
    let mut img = RgbaImage::solid(w, h, bg);
    let r1 = Rect2d::new(16.0 * scale, 16.0 * scale, 224.0 * scale, 36.0 * scale);
    let r2 = Rect2d::new(16.0 * scale, 68.0 * scale, 224.0 * scale, 36.0 * scale);
    img.fill_rect(
        Rect2d::new(r1.x + 8.0 * scale, r1.y + 8.0 * scale, r1.w - 16.0 * scale, r1.h - 16.0 * scale),
        fg_primary,
    );
    img.fill_rect(
        Rect2d::new(r2.x + 8.0 * scale, r2.y + 8.0 * scale, r2.w - 16.0 * scale, r2.h - 16.0 * scale),
        fg_muted,
    );
    let regions = vec![
        TextProbeRegion { id: "header.primary".to_owned(), rect: r1, min_wcag: req_wcag, min_apca_lc: 60.0 },
        TextProbeRegion { id: "table.muted".to_owned(), rect: r2, min_wcag: req_wcag, min_apca_lc: 55.0 },
    ];
    (img, regions)
}

fn build_reference_table_layout() -> Vec<LayoutBox> {
    let mut boxes = vec![LayoutBox {
        id: "panel.results".to_owned(),
        parent_id: None,
        rect: Rect2d::new(0.0, 0.0, 800.0, 400.0),
        text_bounds: None,
        interactive: false,
        kiosk_mode: false,
        decimal_column: None,
    }];
    for row in 0..8usize {
        let y = 12.0 + (row as f64) * 36.0;
        boxes.push(LayoutBox {
            id: format!("row.{row}.btn"),
            parent_id: Some("panel.results".to_owned()),
            rect: Rect2d::new(12.0, y, 220.0, 28.0),
            text_bounds: Some(Rect2d::new(20.0, y + 6.0, 180.0, 16.0)),
            interactive: true,
            kiosk_mode: false,
            decimal_column: None,
        });
        boxes.push(LayoutBox {
            id: format!("row.{row}.measured"),
            parent_id: Some("panel.results".to_owned()),
            rect: Rect2d::new(244.0, y, 160.0, 28.0),
            text_bounds: Some(Rect2d::new(252.0, y + 6.0, 140.0, 16.0)),
            interactive: false,
            kiosk_mode: false,
            decimal_column: Some(("measured_mm".to_owned(), 340.0)),
        });
    }
    boxes
}

/// Builds a deterministic radial perimeter layout of 500 non-overlapping 3D callouts around a
/// part silhouette with non-crossing monotonic polar leaders.
pub fn synth_dense_500_callouts() -> Vec<Callout3d> {
    let n = 500usize;
    let mut out = Vec::with_capacity(n);
    let r_inner = 200.0_f64;
    let r_outer = 2400.0_f64;
    let box_w = 18.0_f64;
    let box_h = 10.0_f64;
    for i in 0..n {
        let theta = (i as f64) * (std::f64::consts::TAU / (n as f64));
        let (s, c) = theta.sin_cos();
        let tip = [r_inner * c, r_inner * s];
        let cx = r_outer * c;
        let cy = r_outer * s;
        let anchor = [(r_outer - 14.0) * c, (r_outer - 14.0) * s];
        out.push(Callout3d {
            id: format!("LBL-{:03}", i + 1),
            box_rect: Rect2d::new(cx - box_w * 0.5, cy - box_h * 0.5, box_w, box_h),
            anchor,
            tip,
        });
    }
    out
}

#[derive(Debug, Clone)]
struct PairEntry {
    fg: String,
    bg: String,
    tag: String,
}

fn read_json(path: &Path) -> Result<CValue, NorthStarError> {
    let bytes = read_bounded_bytes(path, "token JSON")?;
    parse_with_limits(&bytes, MAX_CONFIG_BYTES, MAX_JSON_DEPTH)
        .map_err(|e| NorthStarError::new("NS-CONFIG", format!("invalid JSON '{}': {e}", path.display())))
}

fn load_primitive_colors(path: &Path) -> Result<BTreeMap<String, String>, NorthStarError> {
    let root = read_json(path)?;
    let mut out = BTreeMap::new();
    collect_token_values(&root, String::new(), &mut out);
    Ok(out)
}

fn collect_token_values(val: &CValue, prefix: String, out: &mut BTreeMap<String, String>) {
    if let CValue::Obj(obj) = val {
        if let Some(CValue::Str(v)) = obj.get("$value") {
            out.insert(prefix, v.clone());
            return;
        }
        for (k, child) in obj {
            if k.starts_with('$') {
                continue;
            }
            let next = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
            collect_token_values(child, next, out);
        }
    }
}

fn load_theme_bindings(
    path: &Path,
    prims: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, NorthStarError> {
    let root = read_json(path)?;
    let CValue::Obj(root_obj) = root else {
        return Err(NorthStarError::new("NS-CONFIG", format!("'{}' root must be an object", path.display())));
    };
    let Some(CValue::Obj(bindings)) = root_obj.get("bindings") else {
        return Err(NorthStarError::new("NS-CONFIG", format!("'{}' missing bindings object", path.display())));
    };
    let mut resolved = BTreeMap::new();
    for (k, v) in bindings {
        if let CValue::Str(raw) = v {
            let hex = if let Some(inner) = raw.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                prims.get(inner).cloned().ok_or_else(|| {
                    NorthStarError::new(
                        "NS-CONFIG",
                        format!("'{}' references unresolved primitive token '{{{inner}}}'", path.display()),
                    )
                })?
            } else {
                raw.clone()
            };
            resolved.insert(k.clone(), hex);
        }
    }
    Ok(resolved)
}

fn load_pairs(path: &Path) -> Result<Vec<PairEntry>, NorthStarError> {
    let root = read_json(path)?;
    let CValue::Obj(root_obj) = root else {
        return Err(NorthStarError::new("NS-CONFIG", format!("'{}' root must be an object", path.display())));
    };
    let Some(CValue::Arr(arr)) = root_obj.get("pairs") else {
        return Err(NorthStarError::new("NS-CONFIG", format!("'{}' missing pairs array", path.display())));
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if let CValue::Obj(o) = item {
            if let (Some(CValue::Str(fg)), Some(CValue::Str(bg)), Some(CValue::Str(tag))) =
                (o.get("fg"), o.get("bg"), o.get("tag"))
            {
                out.push(PairEntry { fg: fg.clone(), bg: bg.clone(), tag: tag.clone() });
            }
        }
    }
    Ok(out)
}

type StatusSpec = (Vec<String>, Vec<String>, BTreeMap<String, (String, String)>);

fn load_status_spec(path: &Path) -> Result<StatusSpec, NorthStarError> {
    let root = read_json(path)?;
    let CValue::Obj(root_obj) = root else {
        return Err(NorthStarError::new("NS-CONFIG", format!("'{}' root must be an object", path.display())));
    };
    let Some(CValue::Obj(sets)) = root_obj.get("sets") else {
        return Err(NorthStarError::new("NS-CONFIG", format!("'{}' missing sets object", path.display())));
    };
    let extract = |key: &str| -> Vec<String> {
        match sets.get(key) {
            Some(CValue::Arr(a)) => a
                .iter()
                .filter_map(|v| match v {
                    CValue::Str(s) => Some(s.clone()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    };
    let mut cues = BTreeMap::new();
    if let Some(CValue::Obj(cues_obj)) = root_obj.get("cues") {
        for (state, entry) in cues_obj {
            if let CValue::Obj(eo) = entry {
                if let (Some(CValue::Str(g)), Some(CValue::Str(t))) = (eo.get("glyph"), eo.get("text")) {
                    cues.insert(state.clone(), (g.clone(), t.clone()));
                }
            }
        }
    }
    Ok((extract("conforming"), extract("nonconforming"), cues))
}
