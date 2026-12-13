//! Breaks texts into lines (greedy, at [`break_opportunities`]).

use super::LayoutError;
use crate::text::{break_opportunities, DefaultStyle, FontId, FontSet, ShapedRun, TextWarning};
use std::collections::BTreeSet;

/// A font, its size and the distance between two lines, in micrometres.
#[derive(Debug, Clone, Copy)]
pub(super) struct Style {
    pub font: DefaultStyle,
    pub size: i64,
    pub line: i64,
}

impl Style {
    /// From the top of a line to its baseline: the text stands in the middle of the line, and a fifth of
    /// its size is below the baseline.
    pub const fn baseline(&self) -> i64 {
        (self.line + self.size) / 2 - self.size / 5
    }
}

/// The fonts, and the characters that none of them has.
pub(super) struct Shaper<'a> {
    pub fonts: &'a FontSet,
    pub missing: BTreeSet<u32>,
}

/// The widths a text needs, in micrometres.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Needs {
    /// Of the widest part that has no break.
    pub part: i64,
    /// Of the widest line as it was written.
    pub line: i64,
}

/// A line of the text as it was written: its characters, where they start, how wide they are and whether
/// the line may be broken before them.
struct Chars {
    chars: Vec<(usize, char, i64, bool)>,
}

impl<'a> Shaper<'a> {
    pub fn new(fonts: &'a FontSet) -> Shaper<'a> {
        Shaper { fonts, missing: BTreeSet::new() }
    }

    fn font(&self, style: &Style) -> Result<&'a FontId, LayoutError> {
        self.fonts.default_style(style.font).ok_or(LayoutError::Invalid { field: "fonts", reason: "no default font" })
    }

    fn chars(&self, text: &str, style: &Style) -> Result<Chars, LayoutError> {
        let shaped = self.fonts.shape(self.font(style)?, text, style.size)?;
        let breaks = break_opportunities(text)?;
        let mut breaks = breaks.iter().peekable();
        let glyphs = shaped.runs.iter().flat_map(|r| &r.glyphs);
        let chars = text.char_indices().zip(glyphs).map(|((at, c), g)| {
            let broken = breaks.next_if(|b| **b == at).is_some();
            (at, c, g.advance_um, broken)
        });
        Ok(Chars { chars: chars.collect() })
    }

    pub fn needs(&self, text: &str, style: &Style) -> Result<Needs, LayoutError> {
        let mut needs = Needs::default();
        for written in written_lines(text) {
            let (mut part, mut line) = (0, 0);
            for (_, c, advance, broken) in self.chars(written, style)?.chars {
                if broken {
                    part = 0;
                }
                part += advance;
                line += advance;
                if !is_space(c) {
                    needs.part = needs.part.max(part);
                    needs.line = needs.line.max(line);
                }
            }
        }
        Ok(needs)
    }

    /// The lines of `text` in a column of this width. A part that is wider is broken between characters, so
    /// nothing is lost but the spaces at which a line is broken.
    pub fn wrap(&mut self, text: &str, style: &Style, width: i64) -> Result<Vec<Vec<ShapedRun>>, LayoutError> {
        let mut lines = Vec::new();
        for written in written_lines(text) {
            let Chars { chars } = self.chars(written, style)?;
            let mut start = 0;
            loop {
                let end = line_end(&chars, start, width);
                let offset = |i: usize| chars.get(i).map_or(written.len(), |c| c.0);
                let shown = written.get(offset(start)..offset(end)).unwrap_or_default().trim_end_matches(is_space);
                let shaped = self.fonts.shape(self.font(style)?, shown, style.size)?;
                self.missing.extend(shaped.warnings.iter().filter_map(|w| match w {
                    TextWarning::GlyphMissing { code_point, .. } => Some(*code_point),
                    TextWarning::GlyphShared { .. } => None,
                }));
                lines.push(shaped.runs);
                start = end;
                if start >= chars.len() {
                    break;
                }
            }
        }
        Ok(lines)
    }
}

fn is_space(c: char) -> bool {
    c == ' ' || c == '\t'
}

fn written_lines(text: &str) -> impl Iterator<Item = &str> {
    text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line))
}

/// The end of the line that starts at `start`, at least one character on. Spaces may stand out.
fn line_end(chars: &[(usize, char, i64, bool)], start: usize, width: i64) -> usize {
    let (mut used, mut last_break) = (0, None);
    for (i, (_, c, advance, broken)) in chars.iter().enumerate().skip(start) {
        if *broken && i > start {
            last_break = Some(i);
        }
        used += advance;
        if used > width && !is_space(*c) {
            return last_break.unwrap_or_else(|| i.max(start + 1));
        }
    }
    chars.len()
}
