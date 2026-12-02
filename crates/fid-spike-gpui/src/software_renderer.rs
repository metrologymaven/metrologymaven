//! Pure-Rust software sprite atlas (`PlatformAtlas`) and `gpui::Scene` rasterizer.
//!
//! Rasterizes real GPUI `Scene::batches()` (`Quads` solid fills + borders, `Underlines`, and
//! `MonochromeSprites` alpha-blended glyphs clipped to `content_mask.bounds`) into `image::RgbaImage`.
//! Uses `BTreeMap` exclusively (deterministic ordered maps, safe Rust only, panic-free).

use crate::theme::Rgb8;
use anyhow::Result;
use gpui::{
    AtlasKey, AtlasTextureId, AtlasTextureKind, AtlasTile, Bounds, DevicePixels, Hsla, PlatformAtlas, Point,
    PrimitiveBatch, ScaledPixels, Scene, Size, TileId,
};
use image::{Rgba, RgbaImage};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// Canonical `Ord` key equivalent to `gpui::AtlasKey` so `SoftwareAtlas` uses `BTreeMap` only.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum AtlasCacheKey {
    Glyph {
        font_id: usize,
        glyph_id: u32,
        font_size_bits: u32,
        subpixel_x: u8,
        subpixel_y: u8,
        scale_bits: u32,
        is_emoji: bool,
        subpixel_rendering: bool,
        dilation: u8,
    },
    Svg {
        path: String,
        width: i32,
        height: i32,
    },
    Image {
        image_id: usize,
        frame_index: usize,
    },
}

fn canonical_f32_bits(v: f32) -> u32 {
    if v == 0.0 {
        0.0f32.to_bits()
    } else {
        v.to_bits()
    }
}

impl From<&AtlasKey> for AtlasCacheKey {
    fn from(key: &AtlasKey) -> Self {
        match key {
            AtlasKey::Glyph(params) => Self::Glyph {
                font_id: params.font_id.0,
                glyph_id: params.glyph_id.0,
                font_size_bits: canonical_f32_bits(params.font_size.as_f32()),
                subpixel_x: params.subpixel_variant.x,
                subpixel_y: params.subpixel_variant.y,
                scale_bits: canonical_f32_bits(params.scale_factor),
                is_emoji: params.is_emoji,
                subpixel_rendering: params.subpixel_rendering,
                dilation: params.dilation,
            },
            AtlasKey::Svg(params) => {
                Self::Svg { path: params.path.to_string(), width: params.size.width.0, height: params.size.height.0 }
            }
            AtlasKey::Image(params) => Self::Image { image_id: params.image_id.0, frame_index: params.frame_index },
        }
    }
}

#[derive(Debug, Clone)]
struct StoredTile {
    width: usize,
    height: usize,
    kind: AtlasTextureKind,
    bytes: Vec<u8>,
}

#[derive(Debug, Default)]
struct AtlasInner {
    next_id: u32,
    by_key: BTreeMap<AtlasCacheKey, AtlasTile>,
    by_tile: BTreeMap<u32, StoredTile>,
}

/// Pure-Rust `PlatformAtlas` storing rasterized glyph coverage masks for [`SoftwareSceneRenderer`].
#[derive(Debug, Default, Clone)]
pub struct SoftwareAtlas {
    inner: Arc<Mutex<AtlasInner>>,
}

impl SoftwareAtlas {
    pub fn new() -> Self {
        Self::default()
    }

    fn get_tile(&self, tile_id: u32) -> Option<StoredTile> {
        let guard = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.by_tile.get(&tile_id).cloned()
    }
}

impl PlatformAtlas for SoftwareAtlas {
    fn get_or_insert_with<'a>(
        &self,
        key: AtlasKey,
        build: &mut dyn FnMut() -> Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> Result<Option<AtlasTile>> {
        let cache_key = AtlasCacheKey::from(&key);
        let mut guard = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = guard.by_key.get(&cache_key).copied() {
            return Ok(Some(existing));
        }
        let Some((size, bytes)) = build()? else {
            return Ok(None);
        };
        guard.next_id = guard.next_id.saturating_add(1);
        let tile_id = guard.next_id;
        let kind = key.texture_kind();
        let tile = AtlasTile {
            texture_id: AtlasTextureId { index: tile_id, kind },
            tile_id: TileId(tile_id),
            padding: 0,
            bounds: Bounds { origin: Point::default(), size },
        };
        let width = size.width.0.max(0) as usize;
        let height = size.height.0.max(0) as usize;
        guard.by_tile.insert(tile_id, StoredTile { width, height, kind, bytes: bytes.into_owned() });
        guard.by_key.insert(cache_key, tile);
        Ok(Some(tile))
    }

    fn remove(&self, key: &AtlasKey) {
        let cache_key = AtlasCacheKey::from(key);
        let mut guard = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(tile) = guard.by_key.remove(&cache_key) {
            guard.by_tile.remove(&tile.tile_id.0);
        }
    }

    fn contains(&self, key: &AtlasKey) -> bool {
        let cache_key = AtlasCacheKey::from(key);
        let guard = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.by_key.contains_key(&cache_key)
    }
}

/// Software rasterizer translating GPUI `Scene::batches()` into an RGBA8 image.
#[derive(Debug, Clone)]
pub struct SoftwareSceneRenderer {
    atlas: SoftwareAtlas,
    clear_bg: Rgb8,
}

impl SoftwareSceneRenderer {
    pub fn new(atlas: SoftwareAtlas, clear_bg: Rgb8) -> Self {
        Self { atlas, clear_bg }
    }

    pub fn set_clear_bg(&mut self, clear_bg: Rgb8) {
        self.clear_bg = clear_bg;
    }

    pub fn atlas(&self) -> &SoftwareAtlas {
        &self.atlas
    }

    /// Rasterizes every primitive batch in `scene` in GPUI's sorted draw order.
    pub fn render_scene(&self, scene: &Scene, size: Size<DevicePixels>) -> Result<RgbaImage> {
        let w = u32::try_from(size.width.0.max(1)).map_err(|_| anyhow::anyhow!("invalid target width"))?;
        let h = u32::try_from(size.height.0.max(1)).map_err(|_| anyhow::anyhow!("invalid target height"))?;
        let mut img = RgbaImage::from_pixel(w, h, Rgba([self.clear_bg.r, self.clear_bg.g, self.clear_bg.b, 255]));

        for batch in scene.batches() {
            match batch {
                PrimitiveBatch::Quads(range) => {
                    if let Some(quads) = scene.quads.get(range) {
                        for quad in quads {
                            let clip = clip_rect(&quad.content_mask.bounds, w, h);
                            if let Some(hsla) = quad.background.as_solid() {
                                if hsla.a > 0.0 {
                                    fill_rect(&mut img, &quad.bounds, clip, hsla);
                                }
                            }
                            draw_borders(&mut img, quad, clip);
                        }
                    }
                }
                PrimitiveBatch::Underlines(range) => {
                    if let Some(underlines) = scene.underlines.get(range) {
                        for u in underlines {
                            let clip = clip_rect(&u.content_mask.bounds, w, h);
                            if u.color.a > 0.0 {
                                fill_rect(&mut img, &u.bounds, clip, u.color);
                            }
                        }
                    }
                }
                PrimitiveBatch::MonochromeSprites { range, .. } => {
                    if let Some(sprites) = scene.monochrome_sprites.get(range) {
                        for sprite in sprites {
                            let Some(tile) = self.atlas.get_tile(sprite.tile.tile_id.0) else {
                                continue;
                            };
                            if tile.kind != AtlasTextureKind::Monochrome || tile.width == 0 || tile.height == 0 {
                                continue;
                            }
                            let clip = clip_rect(&sprite.content_mask.bounds, w, h);
                            let dst_x0 = sprite.bounds.origin.x.0.round() as i32;
                            let dst_y0 = sprite.bounds.origin.y.0.round() as i32;
                            let rgba = hsla_to_rgba_u8(sprite.color);
                            let base_a = sprite.color.a.clamp(0.0, 1.0);
                            for ty in 0..tile.height {
                                let dy = dst_y0 + ty as i32;
                                if dy < clip.y0 || dy >= clip.y1 {
                                    continue;
                                }
                                for tx in 0..tile.width {
                                    let dx = dst_x0 + tx as i32;
                                    if dx < clip.x0 || dx >= clip.x1 {
                                        continue;
                                    }
                                    let cov = tile.bytes.get(ty * tile.width + tx).copied().unwrap_or(0);
                                    if cov == 0 {
                                        continue;
                                    }
                                    let alpha = (f32::from(cov) / 255.0) * base_a;
                                    blend_pixel(&mut img, dx as u32, dy as u32, rgba, alpha);
                                }
                            }
                        }
                    }
                }
                PrimitiveBatch::Shadows(_)
                | PrimitiveBatch::Paths(_)
                | PrimitiveBatch::SubpixelSprites { .. }
                | PrimitiveBatch::PolychromeSprites { .. }
                | PrimitiveBatch::Surfaces(_)
                | PrimitiveBatch::NativeViews(_) => {}
            }
        }

        Ok(img)
    }
}

#[derive(Clone, Copy)]
struct IntRect {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

fn clip_rect(bounds: &Bounds<ScaledPixels>, img_w: u32, img_h: u32) -> IntRect {
    let x0 = (bounds.origin.x.0.floor() as i32).clamp(0, img_w as i32);
    let y0 = (bounds.origin.y.0.floor() as i32).clamp(0, img_h as i32);
    let x1 = ((bounds.origin.x.0 + bounds.size.width.0).ceil() as i32).clamp(0, img_w as i32);
    let y1 = ((bounds.origin.y.0 + bounds.size.height.0).ceil() as i32).clamp(0, img_h as i32);
    IntRect { x0, y0, x1, y1 }
}

fn hsla_to_rgba_u8(hsla: Hsla) -> [u8; 3] {
    let rgb = hsla.to_rgb();
    [
        (rgb.r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgb.g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgb.b.clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

fn fill_rect(img: &mut RgbaImage, bounds: &Bounds<ScaledPixels>, clip: IntRect, color: Hsla) {
    let x0 = (bounds.origin.x.0.round() as i32).max(clip.x0);
    let y0 = (bounds.origin.y.0.round() as i32).max(clip.y0);
    let x1 = ((bounds.origin.x.0 + bounds.size.width.0).round() as i32).min(clip.x1);
    let y1 = ((bounds.origin.y.0 + bounds.size.height.0).round() as i32).min(clip.y1);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let rgb = hsla_to_rgba_u8(color);
    let alpha = color.a.clamp(0.0, 1.0);
    for y in y0..y1 {
        for x in x0..x1 {
            blend_pixel(img, x as u32, y as u32, rgb, alpha);
        }
    }
}

fn draw_borders(img: &mut RgbaImage, quad: &gpui::Quad, clip: IntRect) {
    if quad.border_color.a <= 0.0 {
        return;
    }
    let bx = quad.bounds.origin.x.0;
    let by = quad.bounds.origin.y.0;
    let bw = quad.bounds.size.width.0;
    let bh = quad.bounds.size.height.0;
    let t = quad.border_widths.top.0;
    let r = quad.border_widths.right.0;
    let b = quad.border_widths.bottom.0;
    let l = quad.border_widths.left.0;

    if t > 0.0 {
        let top_rect = Bounds {
            origin: Point { x: ScaledPixels(bx), y: ScaledPixels(by) },
            size: Size { width: ScaledPixels(bw), height: ScaledPixels(t) },
        };
        fill_rect(img, &top_rect, clip, quad.border_color);
    }
    if b > 0.0 {
        let bot_rect = Bounds {
            origin: Point { x: ScaledPixels(bx), y: ScaledPixels(by + bh - b) },
            size: Size { width: ScaledPixels(bw), height: ScaledPixels(b) },
        };
        fill_rect(img, &bot_rect, clip, quad.border_color);
    }
    if l > 0.0 {
        let left_rect = Bounds {
            origin: Point { x: ScaledPixels(bx), y: ScaledPixels(by) },
            size: Size { width: ScaledPixels(l), height: ScaledPixels(bh) },
        };
        fill_rect(img, &left_rect, clip, quad.border_color);
    }
    if r > 0.0 {
        let right_rect = Bounds {
            origin: Point { x: ScaledPixels(bx + bw - r), y: ScaledPixels(by) },
            size: Size { width: ScaledPixels(r), height: ScaledPixels(bh) },
        };
        fill_rect(img, &right_rect, clip, quad.border_color);
    }
}

fn blend_pixel(img: &mut RgbaImage, x: u32, y: u32, fg: [u8; 3], alpha: f32) {
    if let Some(dst) = img.get_pixel_mut_checked(x, y) {
        if alpha >= 0.999 {
            *dst = Rgba([fg[0], fg[1], fg[2], 255]);
        } else if alpha > 0.0 {
            let inv = 1.0 - alpha;
            let r = (f32::from(fg[0]) * alpha + f32::from(dst.0[0]) * inv).round() as u8;
            let g = (f32::from(fg[1]) * alpha + f32::from(dst.0[1]) * inv).round() as u8;
            let b = (f32::from(fg[2]) * alpha + f32::from(dst.0[2]) * inv).round() as u8;
            *dst = Rgba([r, g, b, 255]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size, FontId, GlyphId, RenderGlyphParams};

    #[test]
    fn software_atlas_btreemap_roundtrip() -> Result<()> {
        let atlas = SoftwareAtlas::new();
        let key = AtlasKey::Glyph(RenderGlyphParams {
            font_id: FontId(1),
            glyph_id: GlyphId(b'A' as u32),
            font_size: px(14.0),
            subpixel_variant: point(0, 0),
            scale_factor: 1.0,
            is_emoji: false,
            subpixel_rendering: false,
            dilation: 0,
        });
        assert!(!atlas.contains(&key));
        let tile = atlas
            .get_or_insert_with(key.clone(), &mut || {
                Ok(Some((size(DevicePixels(2), DevicePixels(2)), Cow::Owned(vec![255, 0, 0, 255]))))
            })?
            .ok_or_else(|| anyhow::anyhow!("expected tile"))?;
        assert!(atlas.contains(&key));
        let stored = atlas.get_tile(tile.tile_id.0).ok_or_else(|| anyhow::anyhow!("expected stored tile"))?;
        assert_eq!(stored.bytes, vec![255, 0, 0, 255]);
        atlas.remove(&key);
        assert!(!atlas.contains(&key));
        Ok(())
    }
}
