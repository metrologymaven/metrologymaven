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

const MAX_RENDER_DIM: u32 = 16_384;
const MAX_RENDER_PIXELS: u64 = 8192 * 8192;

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
        let pixels = u64::from(w).saturating_mul(u64::from(h));
        if w > MAX_RENDER_DIM || h > MAX_RENDER_DIM || pixels > MAX_RENDER_PIXELS {
            anyhow::bail!("render target {w}x{h} exceeds max {MAX_RENDER_DIM} dim / {MAX_RENDER_PIXELS} pixels");
        }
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
                            if !sprite.color.a.is_finite() || sprite.color.a <= 0.0 {
                                continue;
                            }
                            let ox = sprite.bounds.origin.x.0;
                            let oy = sprite.bounds.origin.y.0;
                            if !ox.is_finite() || !oy.is_finite() {
                                continue;
                            }
                            let clip = clip_rect(&sprite.content_mask.bounds, w, h);
                            if clip.x1 <= clip.x0 || clip.y1 <= clip.y0 {
                                continue;
                            }
                            let dst_x0 = ox.round() as i64;
                            let dst_y0 = oy.round() as i64;
                            let tile_w_i64 = i64::try_from(tile.width).unwrap_or(i64::MAX);
                            let tile_h_i64 = i64::try_from(tile.height).unwrap_or(i64::MAX);
                            if dst_x0 >= clip.x1
                                || dst_y0 >= clip.y1
                                || dst_x0.saturating_add(tile_w_i64) <= clip.x0
                                || dst_y0.saturating_add(tile_h_i64) <= clip.y0
                            {
                                continue;
                            }
                            let tx_start = clip.x0.saturating_sub(dst_x0).clamp(0, tile_w_i64) as usize;
                            let tx_end = clip.x1.saturating_sub(dst_x0).clamp(0, tile_w_i64) as usize;
                            let ty_start = clip.y0.saturating_sub(dst_y0).clamp(0, tile_h_i64) as usize;
                            let ty_end = clip.y1.saturating_sub(dst_y0).clamp(0, tile_h_i64) as usize;

                            let rgba = hsla_to_rgba_u8(sprite.color);
                            let base_a = sprite.color.a.clamp(0.0, 1.0);
                            for ty in ty_start..ty_end {
                                let Some(dy) = dst_y0
                                    .checked_add(i64::try_from(ty).unwrap_or(i64::MAX))
                                    .and_then(|v| u32::try_from(v).ok())
                                else {
                                    continue;
                                };
                                let Some(row_off) = ty.checked_mul(tile.width) else {
                                    continue;
                                };
                                for tx in tx_start..tx_end {
                                    let Some(dx) = dst_x0
                                        .checked_add(i64::try_from(tx).unwrap_or(i64::MAX))
                                        .and_then(|v| u32::try_from(v).ok())
                                    else {
                                        continue;
                                    };
                                    let Some(byte_idx) = row_off.checked_add(tx) else {
                                        continue;
                                    };
                                    let cov = tile.bytes.get(byte_idx).copied().unwrap_or(0);
                                    if cov == 0 {
                                        continue;
                                    }
                                    let alpha = (f32::from(cov) / 255.0) * base_a;
                                    blend_pixel(&mut img, dx, dy, rgba, alpha);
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
    x0: i64,
    y0: i64,
    x1: i64,
    y1: i64,
}

fn clip_rect(bounds: &Bounds<ScaledPixels>, img_w: u32, img_h: u32) -> IntRect {
    let max_w = i64::from(img_w);
    let max_h = i64::from(img_h);
    let x0 = (bounds.origin.x.0.floor() as i64).clamp(0, max_w);
    let y0 = (bounds.origin.y.0.floor() as i64).clamp(0, max_h);
    let x1 = ((bounds.origin.x.0 + bounds.size.width.0).ceil() as i64).clamp(0, max_w);
    let y1 = ((bounds.origin.y.0 + bounds.size.height.0).ceil() as i64).clamp(0, max_h);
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
    if !color.a.is_finite() || color.a <= 0.0 || clip.x1 <= clip.x0 || clip.y1 <= clip.y0 {
        return;
    }
    if !bounds.origin.x.0.is_finite()
        || !bounds.origin.y.0.is_finite()
        || !bounds.size.width.0.is_finite()
        || !bounds.size.height.0.is_finite()
    {
        return;
    }
    let x0 = (bounds.origin.x.0.round() as i64).max(clip.x0);
    let y0 = (bounds.origin.y.0.round() as i64).max(clip.y0);
    let x1 = ((bounds.origin.x.0 + bounds.size.width.0).round() as i64).min(clip.x1);
    let y1 = ((bounds.origin.y.0 + bounds.size.height.0).round() as i64).min(clip.y1);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let rgb = hsla_to_rgba_u8(color);
    let alpha = color.a.clamp(0.0, 1.0);
    for y in y0..y1 {
        let Ok(yu) = u32::try_from(y) else {
            continue;
        };
        for x in x0..x1 {
            let Ok(xu) = u32::try_from(x) else {
                continue;
            };
            blend_pixel(img, xu, yu, rgb, alpha);
        }
    }
}

fn draw_borders(img: &mut RgbaImage, quad: &gpui::Quad, clip: IntRect) {
    if !quad.border_color.a.is_finite() || quad.border_color.a <= 0.0 {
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
    use gpui::{
        point, px, size, ContentMask, Edges, FontId, GlyphId, MonochromeSprite, Quad, RenderGlyphParams,
        SpriteAnimationId, TransformationMatrix,
    };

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

    #[test]
    fn render_scene_extreme_and_non_finite_sprite_and_quad_coords_never_panic() -> Result<()> {
        let atlas = SoftwareAtlas::new();
        let key = AtlasKey::Glyph(RenderGlyphParams {
            font_id: FontId(1),
            glyph_id: GlyphId(b'X' as u32),
            font_size: px(14.0),
            subpixel_variant: point(0, 0),
            scale_factor: 1.0,
            is_emoji: false,
            subpixel_rendering: false,
            dilation: 0,
        });
        let tile = atlas
            .get_or_insert_with(key, &mut || {
                Ok(Some((size(DevicePixels(4), DevicePixels(4)), Cow::Owned(vec![255; 16]))))
            })?
            .ok_or_else(|| anyhow::anyhow!("expected tile"))?;

        let clear = Rgb8 { r: 10, g: 20, b: 30 };
        let fg = Rgb8 { r: 240, g: 245, b: 250 };
        let fg_hsla = fg.to_gpui_hsla();
        let renderer = SoftwareSceneRenderer::new(atlas, clear);
        let full_mask = ContentMask {
            bounds: Bounds {
                origin: point(ScaledPixels(0.0), ScaledPixels(0.0)),
                size: size(ScaledPixels(16.0), ScaledPixels(16.0)),
            },
        };

        let mut scene = Scene::default();
        let hostile_origins = [
            (f32::INFINITY, f32::INFINITY),
            (i32::MAX as f32, i32::MAX as f32),
            (f32::NEG_INFINITY, f32::NEG_INFINITY),
            (i32::MIN as f32, i32::MIN as f32),
            (f32::MAX, f32::MAX),
            (-f32::MAX, -f32::MAX),
            (f32::NAN, f32::NAN),
        ];
        for (idx, (ox, oy)) in hostile_origins.into_iter().enumerate() {
            scene.monochrome_sprites.push(MonochromeSprite {
                order: idx as u32,
                animation: SpriteAnimationId::NONE,
                tile,
                bounds: Bounds {
                    origin: point(ScaledPixels(ox), ScaledPixels(oy)),
                    size: size(ScaledPixels(4.0), ScaledPixels(4.0)),
                },
                content_mask: full_mask,
                color: fg_hsla,
                transformation: TransformationMatrix::unit(),
            });
        }
        // Hostile quad with non-finite origin/border widths must also never panic.
        scene.quads.push(Quad {
            order: 100,
            bounds: Bounds {
                origin: point(ScaledPixels(f32::INFINITY), ScaledPixels(f32::NEG_INFINITY)),
                size: size(ScaledPixels(10.0), ScaledPixels(10.0)),
            },
            content_mask: full_mask,
            background: fg_hsla.into(),
            border_color: fg_hsla,
            border_widths: Edges {
                top: ScaledPixels(f32::INFINITY),
                right: ScaledPixels(f32::NAN),
                bottom: ScaledPixels(f32::INFINITY),
                left: ScaledPixels(2.0),
            },
            ..Quad::default()
        });

        let img = renderer.render_scene(&scene, size(DevicePixels(16), DevicePixels(16)))?;
        assert_eq!(*img.get_pixel(0, 0), Rgba([clear.r, clear.g, clear.b, 255]));
        assert_eq!(*img.get_pixel(15, 15), Rgba([clear.r, clear.g, clear.b, 255]));

        // Verify partially-clipped negative origin (-2, -2) with 4x4 tile paints strictly [0..2, 0..2].
        let mut clipped_scene = Scene::default();
        clipped_scene.monochrome_sprites.push(MonochromeSprite {
            order: 0,
            animation: SpriteAnimationId::NONE,
            tile,
            bounds: Bounds {
                origin: point(ScaledPixels(-2.0), ScaledPixels(-2.0)),
                size: size(ScaledPixels(4.0), ScaledPixels(4.0)),
            },
            content_mask: full_mask,
            color: fg_hsla,
            transformation: TransformationMatrix::unit(),
        });
        let clipped_img = renderer.render_scene(&clipped_scene, size(DevicePixels(16), DevicePixels(16)))?;
        assert_eq!(*clipped_img.get_pixel(1, 1), Rgba([fg.r, fg.g, fg.b, 255]));
        assert_eq!(*clipped_img.get_pixel(2, 2), Rgba([clear.r, clear.g, clear.b, 255]));

        // Oversized target dimensions fail cleanly instead of panicking/OOMing in RgbaImage::from_pixel.
        assert!(renderer.render_scene(&scene, size(DevicePixels(i32::MAX), DevicePixels(i32::MAX))).is_err());
        Ok(())
    }
}
