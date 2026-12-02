//! Pure-Rust deterministic bitmap text system implementing `gpui::PlatformTextSystem`.
//!
//! Embeds an 8×8 printable ASCII monochrome bitmap font (0x20..=0x7E) plus a safe visible
//! fallback box glyph for any non-ASCII code point (zero external font files, zero OS font
//! variance, zero panics on hostile characters).
//!
//! Key `gpui-fast 0.1.20` invariants obeyed:
//! - `FontMetrics.bounding_box` is non-zero (`600 × 1000` in 1000-UPEM space) so
//!   `LineGlyphPainter::may_reach` never culls visible glyphs.
//! - `LineLayout.descent` is **positive** (`0.25 * font_size`) matching `gpui-fast` baseline math.
//! - `glyph_raster_bounds.origin.y` is negative (`-ascent_dev`) so glyphs paint inside `[top, bottom]`.

use anyhow::Result;
use gpui::{
    point, px, size, Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, Hsla, LineLayout, Pixels,
    PlatformTextSystem, RenderGlyphParams, ShapedGlyph, ShapedRun, Size, TextRenderingMode,
};
use std::borrow::Cow;

const FONT_NAME: &str = "MetrologyBitmapMono";
const UNITS_PER_EM: u32 = 1000;
const ASCENT_RATIO: f32 = 0.75;
const DESCENT_RATIO: f32 = 0.25;
const ADVANCE_RATIO: f32 = 0.6;
const FALLBACK_GLYPH_ID: u32 = 0x7F;
const MIN_FONT_SIZE_PX: f32 = 6.0;
const MAX_FONT_SIZE_PX: f32 = 256.0;
const DEFAULT_FONT_SIZE_PX: f32 = 14.0;
const MIN_SCALE_FACTOR: f32 = 0.5;
const MAX_SCALE_FACTOR: f32 = 8.0;
const DEFAULT_SCALE_FACTOR: f32 = 1.0;
/// Upper bound on any single rasterized glyph dimension (`256.0 * 8.0 = 2048` px, max 4 MiB).
const MAX_RASTER_GLYPH_DIM: usize = 2048;

fn sanitize_font_size(font_size_px: f32) -> f32 {
    if font_size_px.is_finite() {
        font_size_px.clamp(MIN_FONT_SIZE_PX, MAX_FONT_SIZE_PX)
    } else {
        DEFAULT_FONT_SIZE_PX
    }
}

fn sanitize_scale_factor(scale_factor: f32) -> f32 {
    if scale_factor.is_finite() {
        scale_factor.clamp(MIN_SCALE_FACTOR, MAX_SCALE_FACTOR)
    } else {
        DEFAULT_SCALE_FACTOR
    }
}

/// Deterministic fixed tabular advance width in logical pixels for a given font size.
pub fn tabular_advance_px(font_size_px: f32) -> f32 {
    (sanitize_font_size(font_size_px) * ADVANCE_RATIO).round().max(6.0)
}

/// Deterministic `PlatformTextSystem` backed by an embedded 8×8 monochrome ASCII bitmap font.
#[derive(Debug, Default, Clone, Copy)]
pub struct BitmapTextSystem;

impl BitmapTextSystem {
    pub fn new() -> Self {
        Self
    }
}

impl PlatformTextSystem for BitmapTextSystem {
    fn add_fonts(&self, _fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        Ok(())
    }

    fn all_font_names(&self) -> Vec<String> {
        vec![FONT_NAME.to_string()]
    }

    fn font_id(&self, _descriptor: &Font) -> Result<FontId> {
        Ok(FontId(1))
    }

    fn font_metrics(&self, _font_id: FontId) -> FontMetrics {
        FontMetrics {
            units_per_em: UNITS_PER_EM,
            ascent: 750.0,
            descent: -250.0,
            line_gap: 0.0,
            underline_position: -100.0,
            underline_thickness: 60.0,
            cap_height: 700.0,
            x_height: 500.0,
            bounding_box: Bounds { origin: point(0.0, -250.0), size: size(600.0, 1000.0) },
        }
    }

    fn typographic_bounds(&self, _font_id: FontId, _glyph_id: GlyphId) -> Result<Bounds<f32>> {
        Ok(Bounds { origin: point(0.0, 0.0), size: size(600.0, 750.0) })
    }

    fn advance(&self, _font_id: FontId, _glyph_id: GlyphId) -> Result<Size<f32>> {
        Ok(size(600.0, 0.0))
    }

    fn glyph_for_char(&self, _font_id: FontId, ch: char) -> Option<GlyphId> {
        let code = ch as u32;
        if (0x20..=0x7E).contains(&code) {
            Some(GlyphId(code))
        } else {
            Some(GlyphId(FALLBACK_GLYPH_ID))
        }
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        if params.glyph_id.0 == 0x20 {
            return Ok(Bounds::default());
        }
        let scale = sanitize_scale_factor(params.scale_factor);
        let fs = sanitize_font_size(params.font_size.as_f32());
        let adv_logical = tabular_advance_px(fs);
        let glyph_w = (adv_logical * scale).round().max(6.0) as i32;
        let glyph_h = (fs * scale).round().max(8.0) as i32;
        let ascent_dev = (fs * ASCENT_RATIO * scale).round() as i32;
        Ok(Bounds {
            origin: point(DevicePixels(0), DevicePixels(-ascent_dev)),
            size: size(DevicePixels(glyph_w), DevicePixels(glyph_h)),
        })
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        let w = raster_bounds.size.width.0.max(0) as usize;
        let h = raster_bounds.size.height.0.max(0) as usize;
        if w == 0 || h == 0 || params.glyph_id.0 == 0x20 {
            return Ok((size(DevicePixels(0), DevicePixels(0)), Vec::new()));
        }
        if w > MAX_RASTER_GLYPH_DIM || h > MAX_RASTER_GLYPH_DIM {
            anyhow::bail!("glyph raster size {w}x{h} exceeds max {MAX_RASTER_GLYPH_DIM}x{MAX_RASTER_GLYPH_DIM}");
        }
        let len = w.checked_mul(h).ok_or_else(|| anyhow::anyhow!("glyph raster size overflow"))?;
        let bitmap = glyph_bitmap_8x8(params.glyph_id.0);
        let mut pixels = vec![0u8; len];
        // Leave 1 px right gap on wider glyphs so consecutive characters remain legible.
        let draw_w = if w >= 7 { w - 1 } else { w };
        let top_pad = h / 10;
        let draw_h = h.saturating_sub(top_pad * 2).max(1);

        for py in 0..draw_h {
            let src_y = (py * 8) / draw_h;
            let row_bits = bitmap[src_y.min(7)];
            let dst_y = top_pad + py;
            if dst_y >= h {
                continue;
            }
            for px_x in 0..draw_w {
                let src_x = (px_x * 8) / draw_w;
                let mask = 0x80u8 >> src_x.min(7);
                if (row_bits & mask) != 0 {
                    if let Some(slot) = pixels.get_mut(dst_y * w + px_x) {
                        *slot = 255;
                    }
                }
            }
        }
        Ok((raster_bounds.size, pixels))
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        let fs = sanitize_font_size(font_size.as_f32());
        let adv = px(tabular_advance_px(fs));
        let default_font = runs.first().map_or(FontId(1), |r| r.font_id);
        let mut x = px(0.0);
        let mut glyphs = Vec::with_capacity(text.len());
        for (byte_idx, ch) in text.char_indices() {
            let gid = self.glyph_for_char(default_font, ch).unwrap_or(GlyphId(FALLBACK_GLYPH_ID));
            glyphs.push(ShapedGlyph { id: gid, position: point(x, px(0.0)), index: byte_idx, is_emoji: false });
            x += adv;
        }
        let shaped_runs =
            if glyphs.is_empty() { Vec::new() } else { vec![ShapedRun { font_id: default_font, glyphs }] };
        LineLayout {
            font_size: px(fs),
            width: x,
            ascent: px(fs * ASCENT_RATIO),
            // Positive descent matches gpui-fast's paint_line baseline offset formula.
            descent: px(fs * DESCENT_RATIO),
            runs: shaped_runs,
            len: text.len(),
        }
    }

    fn recommended_rendering_mode(&self, _font_id: FontId, _font_size: Pixels) -> TextRenderingMode {
        TextRenderingMode::Grayscale
    }

    fn glyph_dilation_for_color(&self, _color: Hsla) -> u8 {
        0
    }
}

/// Clean-room 8×8 monochrome bitmap glyph table for printable ASCII `0x20..=0x7E` plus fallback.
/// Bit 7 (MSB) is leftmost pixel; bit 0 (LSB) is rightmost pixel.
fn glyph_bitmap_8x8(code: u32) -> [u8; 8] {
    match code {
        0x20 => [0x00; 8],                                        // ' '
        0x21 => [0x18, 0x18, 0x18, 0x18, 0x18, 0x00, 0x18, 0x00], // '!'
        0x22 => [0x66, 0x66, 0x24, 0x00, 0x00, 0x00, 0x00, 0x00], // '"'
        0x23 => [0x24, 0x7E, 0x24, 0x24, 0x7E, 0x24, 0x00, 0x00], // '#'
        0x24 => [0x18, 0x3E, 0x58, 0x3C, 0x1A, 0x7C, 0x18, 0x00], // '$'
        0x25 => [0x62, 0x64, 0x08, 0x10, 0x26, 0x46, 0x00, 0x00], // '%'
        0x26 => [0x38, 0x44, 0x38, 0x4A, 0x44, 0x3A, 0x00, 0x00], // '&'
        0x27 => [0x18, 0x18, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00], // '\''
        0x28 => [0x0C, 0x18, 0x30, 0x30, 0x30, 0x18, 0x0C, 0x00], // '('
        0x29 => [0x30, 0x18, 0x0C, 0x0C, 0x0C, 0x18, 0x30, 0x00], // ')'
        0x2A => [0x00, 0x44, 0x28, 0x7C, 0x28, 0x44, 0x00, 0x00], // '*'
        0x2B => [0x00, 0x18, 0x18, 0x7E, 0x18, 0x18, 0x00, 0x00], // '+'
        0x2C => [0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x30, 0x00], // ','
        0x2D => [0x00, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x00, 0x00], // '-'
        0x2E => [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00], // '.'
        0x2F => [0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x00, 0x00], // '/'
        0x30 => [0x3C, 0x66, 0x6E, 0x76, 0x66, 0x66, 0x3C, 0x00], // '0'
        0x31 => [0x18, 0x38, 0x18, 0x18, 0x18, 0x18, 0x7E, 0x00], // '1'
        0x32 => [0x3C, 0x66, 0x06, 0x1C, 0x30, 0x60, 0x7E, 0x00], // '2'
        0x33 => [0x3C, 0x66, 0x06, 0x1C, 0x06, 0x66, 0x3C, 0x00], // '3'
        0x34 => [0x0C, 0x1C, 0x3C, 0x6C, 0x7E, 0x0C, 0x0C, 0x00], // '4'
        0x35 => [0x7E, 0x60, 0x7C, 0x06, 0x06, 0x66, 0x3C, 0x00], // '5'
        0x36 => [0x3C, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x3C, 0x00], // '6'
        0x37 => [0x7E, 0x06, 0x0C, 0x18, 0x30, 0x30, 0x30, 0x00], // '7'
        0x38 => [0x3C, 0x66, 0x66, 0x3C, 0x66, 0x66, 0x3C, 0x00], // '8'
        0x39 => [0x3C, 0x66, 0x66, 0x3E, 0x06, 0x0C, 0x38, 0x00], // '9'
        0x3A => [0x00, 0x18, 0x18, 0x00, 0x18, 0x18, 0x00, 0x00], // ':'
        0x3B => [0x00, 0x18, 0x18, 0x00, 0x18, 0x18, 0x30, 0x00], // ';'
        0x3C => [0x06, 0x0C, 0x18, 0x30, 0x18, 0x0C, 0x06, 0x00], // '<'
        0x3D => [0x00, 0x00, 0x7E, 0x00, 0x7E, 0x00, 0x00, 0x00], // '='
        0x3E => [0x60, 0x30, 0x18, 0x0C, 0x18, 0x30, 0x60, 0x00], // '>'
        0x3F => [0x3C, 0x66, 0x06, 0x1C, 0x18, 0x00, 0x18, 0x00], // '?'
        0x40 => [0x3C, 0x66, 0x6E, 0x6A, 0x6E, 0x60, 0x3C, 0x00], // '@'
        0x41 => [0x18, 0x3C, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x00], // 'A'
        0x42 => [0x7C, 0x66, 0x66, 0x7C, 0x66, 0x66, 0x7C, 0x00], // 'B'
        0x43 => [0x3C, 0x66, 0x60, 0x60, 0x60, 0x66, 0x3C, 0x00], // 'C'
        0x44 => [0x78, 0x6C, 0x66, 0x66, 0x66, 0x6C, 0x78, 0x00], // 'D'
        0x45 => [0x7E, 0x60, 0x60, 0x78, 0x60, 0x60, 0x7E, 0x00], // 'E'
        0x46 => [0x7E, 0x60, 0x60, 0x78, 0x60, 0x60, 0x60, 0x00], // 'F'
        0x47 => [0x3C, 0x66, 0x60, 0x6E, 0x66, 0x66, 0x3E, 0x00], // 'G'
        0x48 => [0x66, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x66, 0x00], // 'H'
        0x49 => [0x3C, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00], // 'I'
        0x4A => [0x1E, 0x0C, 0x0C, 0x0C, 0x6C, 0x6C, 0x38, 0x00], // 'J'
        0x4B => [0x66, 0x6C, 0x78, 0x70, 0x78, 0x6C, 0x66, 0x00], // 'K'
        0x4C => [0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x7E, 0x00], // 'L'
        0x4D => [0x63, 0x77, 0x7F, 0x6B, 0x63, 0x63, 0x63, 0x00], // 'M'
        0x4E => [0x66, 0x76, 0x7E, 0x7E, 0x6E, 0x66, 0x66, 0x00], // 'N'
        0x4F => [0x3C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00], // 'O'
        0x50 => [0x7C, 0x66, 0x66, 0x7C, 0x60, 0x60, 0x60, 0x00], // 'P'
        0x51 => [0x3C, 0x66, 0x66, 0x66, 0x6A, 0x6C, 0x36, 0x00], // 'Q'
        0x52 => [0x7C, 0x66, 0x66, 0x7C, 0x6C, 0x66, 0x66, 0x00], // 'R'
        0x53 => [0x3C, 0x66, 0x60, 0x3C, 0x06, 0x66, 0x3C, 0x00], // 'S'
        0x54 => [0x7E, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00], // 'T'
        0x55 => [0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00], // 'U'
        0x56 => [0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x00], // 'V'
        0x57 => [0x63, 0x63, 0x63, 0x6B, 0x7F, 0x77, 0x63, 0x00], // 'W'
        0x58 => [0x66, 0x66, 0x3C, 0x18, 0x3C, 0x66, 0x66, 0x00], // 'X'
        0x59 => [0x66, 0x66, 0x66, 0x3C, 0x18, 0x18, 0x18, 0x00], // 'Y'
        0x5A => [0x7E, 0x06, 0x0C, 0x18, 0x30, 0x60, 0x7E, 0x00], // 'Z'
        0x5B => [0x3C, 0x30, 0x30, 0x30, 0x30, 0x30, 0x3C, 0x00], // '['
        0x5C => [0x40, 0x20, 0x10, 0x08, 0x04, 0x02, 0x00, 0x00], // '\\'
        0x5D => [0x3C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x3C, 0x00], // ']'
        0x5E => [0x18, 0x3C, 0x66, 0x00, 0x00, 0x00, 0x00, 0x00], // '^'
        0x5F => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x7E, 0x00], // '_'
        0x60 => [0x30, 0x18, 0x0C, 0x00, 0x00, 0x00, 0x00, 0x00], // '`'
        0x61 => [0x00, 0x00, 0x3C, 0x06, 0x3E, 0x66, 0x3E, 0x00], // 'a'
        0x62 => [0x60, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x7C, 0x00], // 'b'
        0x63 => [0x00, 0x00, 0x3C, 0x60, 0x60, 0x66, 0x3C, 0x00], // 'c'
        0x64 => [0x06, 0x06, 0x3E, 0x66, 0x66, 0x66, 0x3E, 0x00], // 'd'
        0x65 => [0x00, 0x00, 0x3C, 0x66, 0x7E, 0x60, 0x3C, 0x00], // 'e'
        0x66 => [0x1C, 0x30, 0x7C, 0x30, 0x30, 0x30, 0x30, 0x00], // 'f'
        0x67 => [0x00, 0x00, 0x3E, 0x66, 0x66, 0x3E, 0x06, 0x3C], // 'g'
        0x68 => [0x60, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x00], // 'h'
        0x69 => [0x18, 0x00, 0x38, 0x18, 0x18, 0x18, 0x3C, 0x00], // 'i'
        0x6A => [0x0C, 0x00, 0x1C, 0x0C, 0x0C, 0x6C, 0x38, 0x00], // 'j'
        0x6B => [0x60, 0x60, 0x66, 0x6C, 0x78, 0x6C, 0x66, 0x00], // 'k'
        0x6C => [0x38, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00], // 'l'
        0x6D => [0x00, 0x00, 0x76, 0x7F, 0x6B, 0x63, 0x63, 0x00], // 'm'
        0x6E => [0x00, 0x00, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x00], // 'n'
        0x6F => [0x00, 0x00, 0x3C, 0x66, 0x66, 0x66, 0x3C, 0x00], // 'o'
        0x70 => [0x00, 0x00, 0x7C, 0x66, 0x66, 0x7C, 0x60, 0x60], // 'p'
        0x71 => [0x00, 0x00, 0x3E, 0x66, 0x66, 0x3E, 0x06, 0x06], // 'q'
        0x72 => [0x00, 0x00, 0x7C, 0x66, 0x60, 0x60, 0x60, 0x00], // 'r'
        0x73 => [0x00, 0x00, 0x3E, 0x60, 0x3C, 0x06, 0x7C, 0x00], // 's'
        0x74 => [0x30, 0x30, 0x7C, 0x30, 0x30, 0x36, 0x1C, 0x00], // 't'
        0x75 => [0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x3E, 0x00], // 'u'
        0x76 => [0x00, 0x00, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x00], // 'v'
        0x77 => [0x00, 0x00, 0x63, 0x63, 0x6B, 0x7F, 0x36, 0x00], // 'w'
        0x78 => [0x00, 0x00, 0x66, 0x3C, 0x18, 0x3C, 0x66, 0x00], // 'x'
        0x79 => [0x00, 0x00, 0x66, 0x66, 0x66, 0x3E, 0x06, 0x3C], // 'y'
        0x7A => [0x00, 0x00, 0x7E, 0x0C, 0x18, 0x30, 0x7E, 0x00], // 'z'
        0x7B => [0x0E, 0x18, 0x18, 0x70, 0x18, 0x18, 0x0E, 0x00], // '{'
        0x7C => [0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00], // '|'
        0x7D => [0x70, 0x18, 0x18, 0x0E, 0x18, 0x18, 0x70, 0x00], // '}'
        0x7E => [0x32, 0x4C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // '~'
        _ => [0x7E, 0x42, 0x5A, 0x5A, 0x5A, 0x42, 0x7E, 0x00],    // safe fallback box
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::FontId;

    #[test]
    fn bitmap_text_metrics_and_non_ascii_fallback() -> Result<()> {
        let ts = BitmapTextSystem::new();
        let metrics = ts.font_metrics(FontId(1));
        assert!(metrics.bounding_box.size.width > 0.0);
        assert!(metrics.bounding_box.size.height > 0.0);

        let line = ts.layout_line("0.0500 \u{202e}", px(14.0), &[]);
        assert!(line.ascent.as_f32() > 0.0);
        assert!(line.descent.as_f32() > 0.0, "gpui-fast requires positive LineLayout.descent");

        let space_id = ts.glyph_for_char(FontId(1), ' ').ok_or_else(|| anyhow::anyhow!("missing space glyph"))?;
        let space_bounds = ts.glyph_raster_bounds(&RenderGlyphParams {
            font_id: FontId(1),
            glyph_id: space_id,
            font_size: px(14.0),
            subpixel_variant: point(0, 0),
            scale_factor: 1.0,
            is_emoji: false,
            subpixel_rendering: false,
            dilation: 0,
        })?;
        assert_eq!(space_bounds.size.width.0, 0);

        let fallback_id =
            ts.glyph_for_char(FontId(1), '\u{202e}').ok_or_else(|| anyhow::anyhow!("missing fallback glyph"))?;
        let params = RenderGlyphParams {
            font_id: FontId(1),
            glyph_id: fallback_id,
            font_size: px(14.0),
            subpixel_variant: point(0, 0),
            scale_factor: 2.0,
            is_emoji: false,
            subpixel_rendering: false,
            dilation: 0,
        };
        let bounds = ts.glyph_raster_bounds(&params)?;
        assert!(bounds.origin.y.0 < 0, "glyph origin.y must be -ascent_dev");
        let (sz, bytes) = ts.rasterize_glyph(&params, bounds)?;
        assert_eq!(bytes.len(), (sz.width.0 * sz.height.0) as usize);
        assert!(bytes.contains(&255));
        Ok(())
    }

    #[test]
    fn bitmap_text_guards_infinite_and_extreme_scale_and_font_size() -> Result<()> {
        let ts = BitmapTextSystem::new();
        let gid = ts.glyph_for_char(FontId(1), 'A').ok_or_else(|| anyhow::anyhow!("missing A glyph"))?;

        for (scale, fs) in [
            (f32::INFINITY, 14.0),
            (f32::NEG_INFINITY, 14.0),
            (f32::NAN, 14.0),
            (1_000.0, 14.0),
            (1.0, f32::INFINITY),
            (1.0, f32::NEG_INFINITY),
            (1.0, f32::NAN),
            (1.0, 10_000.0),
            (f32::INFINITY, f32::INFINITY),
            (0.0, -5.0),
        ] {
            let params = RenderGlyphParams {
                font_id: FontId(1),
                glyph_id: gid,
                font_size: px(fs),
                subpixel_variant: point(0, 0),
                scale_factor: scale,
                is_emoji: false,
                subpixel_rendering: false,
                dilation: 0,
            };
            let bounds = ts.glyph_raster_bounds(&params)?;
            assert!(bounds.size.width.0 > 0 && (bounds.size.width.0 as usize) <= MAX_RASTER_GLYPH_DIM);
            assert!(bounds.size.height.0 > 0 && (bounds.size.height.0 as usize) <= MAX_RASTER_GLYPH_DIM);
            assert!(bounds.origin.y.0 < 0);
            let (sz, bytes) = ts.rasterize_glyph(&params, bounds)?;
            assert_eq!(bytes.len(), (sz.width.0 as usize) * (sz.height.0 as usize));
            assert!(bytes.contains(&255));
        }

        // Direct hostile raster_bounds bypassing glyph_raster_bounds must return Err without OOM.
        let params = RenderGlyphParams {
            font_id: FontId(1),
            glyph_id: gid,
            font_size: px(14.0),
            subpixel_variant: point(0, 0),
            scale_factor: 1.0,
            is_emoji: false,
            subpixel_rendering: false,
            dilation: 0,
        };
        let huge_bounds = Bounds {
            origin: point(DevicePixels(0), DevicePixels(0)),
            size: size(DevicePixels(i32::MAX), DevicePixels(i32::MAX)),
        };
        assert!(ts.rasterize_glyph(&params, huge_bounds).is_err());

        // layout_line also yields finite metrics on non-finite font sizes.
        let line = ts.layout_line("0.0500", px(f32::INFINITY), &[]);
        assert!(line.width.as_f32().is_finite() && line.width.as_f32() > 0.0);
        assert!(line.ascent.as_f32().is_finite() && line.ascent.as_f32() > 0.0);
        assert!(line.descent.as_f32().is_finite() && line.descent.as_f32() > 0.0);
        assert!(tabular_advance_px(f32::INFINITY).is_finite());
        Ok(())
    }
}
