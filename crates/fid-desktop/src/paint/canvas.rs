//! An RGBA8 canvas with clipped rectangles and glyph masks. Coordinates are physical pixels.
use super::font::Mask;
use crate::DesktopError;
use fid_shell::Rgb8;

/// The largest canvas side.
pub const MAX_SIDE: u32 = 16_384;

/// A rectangle in physical pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(self) -> f32 {
        self.y + self.h
    }
    /// The common part, with no negative side.
    pub fn intersect(self, o: Self) -> Self {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        let (r, b) = (self.right().min(o.right()), self.bottom().min(o.bottom()));
        Self::new(x, y, (r - x).max(0.), (b - y).max(0.))
    }
    pub fn is_empty(self) -> bool {
        self.w <= 0. || self.h <= 0.
    }
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }
    pub fn inset(self, d: f32) -> Self {
        Self::new(self.x + d, self.y + d, (self.w - 2. * d).max(0.), (self.h - 2. * d).max(0.))
    }
}

/// Straight-alpha RGBA8 pixels, row by row. Alpha is 0 only where a 3D view shows through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Canvas {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Canvas {
    pub fn new(width: u32, height: u32, colour: Rgb8) -> Result<Self, DesktopError> {
        let size = DesktopError::Size { width, height };
        if width == 0 || height == 0 || width.max(height) > MAX_SIDE {
            return Err(size);
        }
        let pixels = usize::try_from(u64::from(width) * u64::from(height)).map_err(|_| size)?;
        let [r, g, b] = colour.to_array();
        Ok(Self { width, height, rgba: [r, g, b, 255].repeat(pixels) })
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
    pub fn bounds(&self) -> Rect {
        Rect::new(0., 0., self.width as f32, self.height as f32)
    }
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let at = (y as usize * self.width as usize + x as usize) * 4;
        self.rgba.get(at..at + 4)?.try_into().ok()
    }

    /// The pixel columns and rows whose centres `rect` covers, inside `clip` and the canvas.
    fn span(&self, rect: Rect, clip: Rect) -> [usize; 4] {
        let r = rect.intersect(clip).intersect(self.bounds());
        if r.is_empty() {
            return [0; 4];
        }
        [r.x, r.right(), r.y, r.bottom()].map(|v| v.round() as usize)
    }
    fn row(&mut self, y: usize, x0: usize, x1: usize) -> &mut [u8] {
        let start = (y * self.width as usize + x0) * 4;
        let end = (y * self.width as usize + x1) * 4;
        self.rgba.get_mut(start..end).unwrap_or_default()
    }

    pub fn fill(&mut self, rect: Rect, colour: Rgb8, clip: Rect) {
        let [r, g, b] = colour.to_array();
        self.fill_raw(rect, [r, g, b, 255], clip);
    }
    /// Makes a region transparent, so that the 3D view under the canvas shows through.
    pub fn punch(&mut self, rect: Rect, clip: Rect) {
        self.fill_raw(rect, [0; 4], clip);
    }
    fn fill_raw(&mut self, rect: Rect, rgba: [u8; 4], clip: Rect) {
        let [x0, x1, y0, y1] = self.span(rect, clip);
        for y in y0..y1 {
            for px in self.row(y, x0, x1).chunks_exact_mut(4) {
                px.copy_from_slice(&rgba);
            }
        }
    }

    /// A frame of `width` pixels inside `rect`.
    pub fn frame(&mut self, rect: Rect, width: f32, colour: Rgb8, clip: Rect) {
        let t = width.round().max(1.).min(rect.h / 2.).min(rect.w / 2.);
        self.fill(Rect::new(rect.x, rect.y, rect.w, t), colour, clip);
        self.fill(Rect::new(rect.x, rect.bottom() - t, rect.w, t), colour, clip);
        self.fill(Rect::new(rect.x, rect.y, t, rect.h), colour, clip);
        self.fill(Rect::new(rect.right() - t, rect.y, t, rect.h), colour, clip);
    }

    /// A filled rectangle with rounded, anti-aliased corners.
    pub fn round(&mut self, rect: Rect, radius: f32, colour: Rgb8, clip: Rect) {
        let radius = radius.min(rect.w / 2.).min(rect.h / 2.).max(0.);
        let [x0, x1, y0, y1] = self.span(rect, clip);
        let rgb = colour.to_array();
        for y in y0..y1 {
            let cy = y as f32 + 0.5;
            let dy = (rect.y + radius - cy).max(cy - (rect.bottom() - radius)).max(0.);
            for (x, px) in (x0..x1).zip(self.row(y, x0, x1).chunks_exact_mut(4)) {
                let cx = x as f32 + 0.5;
                let dx = (rect.x + radius - cx).max(cx - (rect.right() - radius)).max(0.);
                let cover = (radius + 0.5 - dx.hypot(dy)).clamp(0., 1.);
                blend(px, rgb, (cover * 255.) as u8);
            }
        }
    }

    /// Lines of one thickness from point to point, all within `rect`. Where they cross, they are not
    /// darker.
    pub(super) fn lines(&mut self, lines: &[Vec<[f32; 2]>], rect: Rect, thick: f32, colour: Rgb8, clip: Rect) {
        let [x0, x1, y0, y1] = self.span(rect, clip);
        let rgb = colour.to_array();
        let far = |p: [f32; 2], a: [f32; 2], b: [f32; 2]| {
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let along = ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy).max(f32::MIN_POSITIVE);
            let t = along.clamp(0., 1.);
            (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
        };
        for y in y0..y1 {
            for (x, px) in (x0..x1).zip(self.row(y, x0, x1).chunks_exact_mut(4)) {
                let p = [x as f32 + 0.5, y as f32 + 0.5];
                let ends = lines.iter().flat_map(|line| line.iter().zip(line.iter().skip(1)));
                let near = ends.map(|(a, b)| far(p, *a, *b)).fold(f32::INFINITY, f32::min);
                let cover = (thick / 2. + 0.5 - near).clamp(0., 1.);
                blend(px, rgb, (cover * 255.) as u8);
            }
        }
    }

    /// Blends one glyph mask with its origin on the baseline at (`x`, `y`).
    pub(super) fn glyph(&mut self, mask: &Mask, x: i32, y: i32, colour: Rgb8, clip: Rect) {
        let clip = clip.intersect(self.bounds());
        if clip.is_empty() || mask.width == 0 {
            return;
        }
        let limits = [clip.x, clip.right(), clip.y, clip.bottom()].map(|v| v.round() as i32);
        let rgb = colour.to_array();
        for (dy, line) in (0_i32..).zip(mask.alpha.chunks_exact(mask.width)) {
            let py = y - mask.top + dy;
            if py < limits[2] || py >= limits[3] {
                continue;
            }
            for (dx, &a) in (0_i32..).zip(line) {
                let px = x + mask.left + dx;
                if a == 0 || px < limits[0] || px >= limits[1] {
                    continue;
                }
                // Both are inside the canvas, so neither is negative.
                let (px, py) = (px.unsigned_abs() as usize, py.unsigned_abs() as usize);
                blend(self.row(py, px, px + 1), rgb, a);
            }
        }
    }
}

fn blend(px: &mut [u8], rgb: [u8; 3], a: u8) {
    let [r, g, b, alpha] = px else { return };
    let mix = |under: u8, over: u8| {
        ((u16::from(under) * (255 - u16::from(a)) + u16::from(over) * u16::from(a) + 127) / 255) as u8
    };
    [*r, *g, *b] = [mix(*r, rgb[0]), mix(*g, rgb[1]), mix(*b, rgb[2])];
    *alpha = (*alpha).max(a);
}
