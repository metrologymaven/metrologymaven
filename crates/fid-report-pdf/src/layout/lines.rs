//! Breaks texts into lines (greedy, at [`break_opportunities`]).

use super::content::{identifiers, unbroken};
use super::LayoutError;
use crate::picture::Pictures;
use crate::text::{break_opportunities, DefaultStyle, FontId, FontSet, Shaped, ShapedRun, TextError, TextWarning};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;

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

/// Most bytes of text that are set or shown for one report. A dense table of 200,000 rows needs less.
const MAX_WORK: usize = 100_000_000;

/// The fonts, and the characters that none of them has.
pub(super) struct Shaper<'a> {
    fonts: &'a FontSet,
    /// The files of the pictures that a block may name.
    pub pictures: &'a Pictures,
    /// Each with the block in which it is first used.
    pub missing: BTreeMap<u32, String>,
    /// The block whose texts are set now.
    pub block: String,
    work: usize,
}

/// The widths a text needs, in micrometres.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Needs {
    /// Of the widest part that has no break.
    pub part: i64,
    /// Of the widest part that must not be broken.
    pub whole: i64,
    /// Of the widest line as it was written.
    pub line: i64,
}

/// A line of the text as it was written.
type Chars = Vec<Char>;

struct Char {
    at: usize,
    c: char,
    advance: i64,
    /// Whether a line may end before it.
    broken: bool,
    /// Whether it must stay with the character before it.
    glued: bool,
}

impl<'a> Shaper<'a> {
    pub fn new(fonts: &'a FontSet, pictures: &'a Pictures) -> Shaper<'a> {
        Shaper { fonts, pictures, missing: BTreeMap::new(), block: String::new(), work: 0 }
    }

    pub fn refused(&self, reason: impl Into<Cow<'static, str>>) -> LayoutError {
        LayoutError::UnsupportedBlock { block: self.block.clone(), reason: reason.into() }
    }

    /// Counts bytes of text that are set, or that are shown once more, so a hostile report has an end.
    pub fn count(&mut self, bytes: usize) -> Result<(), LayoutError> {
        self.work = self.work.saturating_add(bytes);
        if self.work > MAX_WORK {
            return Err(self.refused("more text than a report may have"));
        }
        Ok(())
    }

    /// Sets a text. All texts go through here.
    fn shape(&mut self, text: &str, style: &Style) -> Result<Shaped, LayoutError> {
        self.count(text.len())?;
        self.fonts.shape(self.font(style)?, text, style.size).map_err(|e| match e {
            TextError::Limit { what } => self.refused(what),
            e => e.into(),
        })
    }

    fn font(&self, style: &Style) -> Result<&'a FontId, LayoutError> {
        self.fonts.default_style(style.font).ok_or(LayoutError::Invalid { field: "fonts", reason: "no default font" })
    }

    /// The characters of `text`, which starts at `offset` of the text in which the `whole` ranges are.
    fn chars(
        &mut self,
        text: &str,
        offset: usize,
        whole: &[Range<usize>],
        style: &Style,
    ) -> Result<Chars, LayoutError> {
        let shaped = self.shape(text, style)?;
        let breaks = break_opportunities(text)?;
        let mut breaks = breaks.iter().peekable();
        let glyphs = shaped.runs.iter().flat_map(|r| &r.glyphs);
        let mut held = vec![false; text.len()];
        let mut hold = |start: usize, parts: Vec<Range<usize>>| {
            for part in parts {
                if let Some(inner) = held.get_mut(start + part.start + 1..start + part.end) {
                    inner.fill(true);
                }
            }
        };
        hold(0, unbroken(text, false));
        let named = identifiers(text);
        for range in whole {
            let (start, end) = (range.start.max(offset) - offset, range.end.saturating_sub(offset).min(text.len()));
            if let Some(value) = text.get(start..end) {
                hold(start, unbroken(value, true));
            }
        }
        let chars = text.char_indices().zip(glyphs).map(|((at, c), g)| {
            let glued = held.get(at) == Some(&true);
            let inner = named.iter().any(|word| word.start < at && at < word.end);
            let broken = breaks.next_if(|b| **b == at).is_some() && !glued && !inner;
            Char { at, c, advance: g.advance_um, broken, glued }
        });
        Ok(chars.collect())
    }

    /// `whole` as for [`Shaper::wrap`].
    pub fn needs(&mut self, text: &str, whole: &[Range<usize>], style: &Style) -> Result<Needs, LayoutError> {
        let mut needs = Needs::default();
        for (offset, written) in written_lines(text) {
            let (mut part, mut whole_part, mut line) = (0, 0, 0);
            for Char { c, advance, broken, glued, .. } in self.chars(written, offset, whole, style)? {
                if broken {
                    part = 0;
                }
                if glued {
                    whole_part += advance;
                    needs.whole = needs.whole.max(whole_part);
                } else {
                    whole_part = advance;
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
    /// nothing is lost but the spaces at which a line is broken. A number with its unit and, in the `whole` ranges,
    /// every word is not broken: if one is too wide, the block is refused.
    pub fn wrap(
        &mut self,
        text: &str,
        whole: &[Range<usize>],
        style: &Style,
        width: i64,
    ) -> Result<Vec<Vec<ShapedRun>>, LayoutError> {
        let mut lines = Vec::new();
        for (offset, written) in written_lines(text) {
            let chars = self.chars(written, offset, whole, style)?;
            let mut start = 0;
            loop {
                let end = line_end(&chars, start, width)
                    .ok_or_else(|| self.refused(format!("\"{}\" is wider than its line", shortened(written))))?;
                let at = |i: usize| chars.get(i).map_or(written.len(), |c| c.at);
                let shown = written.get(at(start)..at(end)).unwrap_or_default().trim_end_matches(is_space);
                let shaped = self.shape(shown, style)?;
                for warning in &shaped.warnings {
                    if let TextWarning::GlyphMissing { code_point, .. } = warning {
                        self.missing.entry(*code_point).or_insert_with(|| self.block.clone());
                    }
                }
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

/// At most the first 40 characters of `text`, for a message.
pub(super) fn shortened(text: &str) -> String {
    const MOST: usize = 40;
    let mut short: String = text.chars().take(MOST).map(|c| if c.is_control() { ' ' } else { c }).collect();
    if text.chars().nth(MOST).is_some() {
        short.push('\u{2026}');
    }
    short
}

fn is_space(c: char) -> bool {
    c == ' ' || c == '\t'
}

/// The lines as they were written, each with where it starts.
fn written_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut next = 0;
    text.split('\n').map(move |line| {
        let start = next;
        next += line.len() + 1;
        (start, line.strip_suffix('\r').unwrap_or(line))
    })
}

/// The end of the line that starts at `start`, at least one character on, or nothing if a value would have to
/// be broken. Spaces may stand out, but no more of them than fill another line.
fn line_end(chars: &[Char], start: usize, width: i64) -> Option<usize> {
    let (mut used, mut last_break) = (0, None);
    for (i, char) in chars.iter().enumerate().skip(start) {
        if char.broken && i > start {
            last_break = Some(i);
        }
        used += char.advance;
        if used > width && (!is_space(char.c) || used > 2 * width) {
            return last_break
                .or_else(|| (start + 1..=i.max(start + 1)).rev().find(|&i| chars.get(i).is_none_or(|c| !c.glued)));
        }
    }
    Some(chars.len())
}
