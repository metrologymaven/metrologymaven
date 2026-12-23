//! Text measuring and rasterization with the project's own report fonts. No system font is read,
//! so a frame looks the same on every machine.
use super::canvas::{Canvas, Rect};
use crate::DesktopError;
use fid_shell::Rgb8;
use std::collections::HashMap;
use std::sync::Arc;
use swash::scale::{Render, ScaleContext, Source};
use swash::zeno::{Format, Vector};
use swash::FontRef;

/// A bundled face.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Face {
    Regular,
    Bold,
    Mono,
}
impl Face {
    const ALL: [Self; 3] = [Self::Regular, Self::Bold, Self::Mono];
    fn id(self) -> &'static str {
        match self {
            Self::Regular => "sans-regular",
            Self::Bold => "sans-bold",
            Self::Mono => "mono-regular",
        }
    }
}

/// A rasterized glyph: 8-bit coverage, and where it sits relative to the pen on the baseline.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Mask {
    pub left: i32,
    pub top: i32,
    pub width: usize,
    pub alpha: Vec<u8>,
}

/// Sub-pixel pen positions per pixel.
const STEPS: f32 = 4.;
/// Cached glyphs before the cache starts again (a frame uses a few hundred).
const MAX_CACHED: usize = 8192;

type Key = (Face, u16, u32, u8);

/// The bundled faces and their glyph cache.
pub struct Fonts {
    faces: [FontRef<'static>; 3],
    context: ScaleContext,
    cache: HashMap<Key, Arc<Mask>>,
}

impl std::fmt::Debug for Fonts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fonts").field("cached", &self.cache.len()).finish()
    }
}

impl Fonts {
    pub fn bundled() -> Result<Self, DesktopError> {
        let load = |face: Face| {
            fid_report_pdf::text::bundled_font_bytes(face.id())
                .and_then(|bytes| FontRef::from_index(bytes, 0))
                .ok_or_else(|| DesktopError::Font(format!("{} is not readable", face.id())))
        };
        let [a, b, c] = Face::ALL.map(load);
        Ok(Self { faces: [a?, b?, c?], context: ScaleContext::new(), cache: HashMap::new() })
    }

    fn face(&self, face: Face) -> FontRef<'static> {
        self.faces[face as usize]
    }

    /// Ascent and descent of a line at `px`.
    pub fn line(&self, face: Face, px: f32) -> (f32, f32) {
        let m = self.face(face).metrics(&[]).scale(px);
        (m.ascent, m.descent)
    }

    /// The width of `text` at `px`.
    pub fn width(&self, face: Face, px: f32, text: &str) -> f32 {
        let font = self.face(face);
        let (map, metrics) = (font.charmap(), font.glyph_metrics(&[]).scale(px));
        text.chars().map(|c| advance(&metrics, map.map(c), px)).sum()
    }

    /// The length in bytes of the longest start of `text` that is no wider than `max`, and at least of
    /// its first character.
    pub fn fitting(&self, face: Face, px: f32, text: &str, max: f32) -> usize {
        let font = self.face(face);
        let (map, metrics) = (font.charmap(), font.glyph_metrics(&[]).scale(px));
        let mut width = 0.;
        for (at, c) in text.char_indices() {
            width += advance(&metrics, map.map(c), px);
            if at > 0 && width > max {
                return at;
            }
        }
        text.len()
    }

    /// `text` in lines that are no wider than `max`, broken between words, and in a word only where it
    /// is wider than a line: scripts without spaces, long names. No character but white space is lost.
    pub fn lines(&self, face: Face, px: f32, text: &str, max: f32) -> Vec<String> {
        let space = self.width(face, px, " ");
        let (mut lines, mut used) = (vec![String::new()], 0.);
        for mut word in text.split_whitespace() {
            let mut w = self.width(face, px, word);
            if used > 0. && used + space + w > max {
                lines.push(String::new());
                used = 0.;
            }
            while w > max {
                let (start, rest) = word.split_at(self.fitting(face, px, word, max));
                if rest.is_empty() {
                    break;
                }
                if let Some(line) = lines.last_mut() {
                    line.push_str(start);
                }
                lines.push(String::new());
                (word, w) = (rest, self.width(face, px, rest));
            }
            if let Some(line) = lines.last_mut() {
                if used > 0. {
                    line.push(' ');
                    used += space;
                }
                line.push_str(word);
                used += w;
            }
        }
        lines
    }

    /// The mark of a cut: a font without the character gets three stops.
    pub fn dots(&self, face: Face) -> &'static str {
        if self.face(face).charmap().map('…') == 0 {
            "..."
        } else {
            "…"
        }
    }

    /// `text`, or its longest start that fits in `max` with an ellipsis after it.
    pub fn fit(&self, face: Face, px: f32, text: &str, max: f32) -> String {
        if self.width(face, px, text) <= max {
            return text.to_string();
        }
        let font = self.face(face);
        let (map, metrics) = (font.charmap(), font.glyph_metrics(&[]).scale(px));
        let dots = self.dots(face);
        let mut left = max - self.width(face, px, dots);
        let mut out = String::new();
        for c in text.chars() {
            left -= advance(&metrics, map.map(c), px);
            if left < 0. {
                break;
            }
            out.push(c);
        }
        if left < 0. && out.is_empty() && max < self.width(face, px, dots) {
            return out;
        }
        out.truncate(out.trim_end().len());
        out.push_str(dots);
        out
    }

    /// Draws `text` with its line box starting at (`x`, `y`) and returns its width. A character
    /// that the font does not have is drawn as a box.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        canvas: &mut Canvas,
        face: Face,
        px: f32,
        [x, y]: [f32; 2],
        text: &str,
        colour: Rgb8,
        clip: Rect,
    ) -> f32 {
        let font = self.face(face);
        let (map, metrics) = (font.charmap(), font.glyph_metrics(&[]).scale(px));
        let baseline = (y + self.line(face, px).0).round();
        let mut pen = x;
        for c in text.chars() {
            let glyph = map.map(c);
            let step = advance(&metrics, glyph, px);
            if glyph == 0 && !c.is_whitespace() {
                let h = px * 0.7;
                let cell = Rect::new(pen + 1., baseline - h, (step - 2.).max(3.), h);
                canvas.frame(cell, (px / 14.).max(1.), colour, clip);
            } else if !c.is_whitespace() {
                let whole = pen.floor();
                let sub = ((pen - whole) * STEPS) as u8;
                let mask = self.mask(font, (face, glyph, px.to_bits(), sub));
                canvas.glyph(&mask, whole as i32, baseline as i32, colour, clip);
            }
            pen += step;
        }
        pen - x
    }

    fn mask(&mut self, font: FontRef<'static>, key: Key) -> Arc<Mask> {
        if let Some(mask) = self.cache.get(&key) {
            return Arc::clone(mask);
        }
        let (_, glyph, bits, sub) = key;
        let mut scaler = self.context.builder(font).size(f32::from_bits(bits)).hint(false).build();
        let image = Render::new(&[Source::Outline])
            .format(Format::Alpha)
            .offset(Vector::new(f32::from(sub) / STEPS, 0.))
            .render(&mut scaler, glyph);
        let mask = Arc::new(image.map_or_else(Mask::default, |i| Mask {
            left: i.placement.left,
            top: i.placement.top,
            width: i.placement.width as usize,
            alpha: i.data,
        }));
        if self.cache.len() >= MAX_CACHED {
            self.cache.clear();
        }
        self.cache.insert(key, Arc::clone(&mask));
        mask
    }
}

fn advance(metrics: &swash::GlyphMetrics<'_>, glyph: u16, px: f32) -> f32 {
    let w = metrics.advance_width(glyph);
    if w > 0. {
        w
    } else {
        px * 0.6
    }
}
