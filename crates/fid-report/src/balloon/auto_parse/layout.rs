//! Text runs to lines: pieces of one word, deviations and limits drawn on top of each other, and
//! what stands next to each other, also across the compartments of a frame.
//!
//! Every text is first turned so that it reads from left to right: `u` goes along the text, `v` down
//! from it. All lengths are integers in 0.01 mm and all limits are parts of the height of the
//! letters. Neighbours are looked up in an index, and at most [`MAX_LOOK`] texts and
//! [`MAX_LOOK_BOXES`] boxes are looked at, so the work grows with the number of runs and not with its
//! square.

use super::grammar::{above, close_to, goes_on};
use super::model::Reason;
use super::token::{tokens, Gap, Number, Tok, Token};
use crate::balloon::auto_text::{DrawingTextMap, SheetRect, TextRun};
use crate::doc::text::MAX_TEXT_BYTES;
use std::collections::btree_map::Entry;
use std::collections::BTreeMap;

/// Most neighbours looked at for one text.
const MAX_LOOK: usize = 128;
/// Most boxes looked at for one text. Hatching is many short lines, so there can be more of them.
const MAX_LOOK_BOXES: usize = 512;
/// Coordinates are cut to this, far outside of any sheet, so that sums cannot overflow.
const FAR: i64 = 1_000_000_000;
/// Letters count as at most this high.
const MAX_HEIGHT: i64 = 5_000;
/// A compartment of a frame is at most this many letter heights wide.
const MOST_CELL: i64 = 6;
/// Height of a band of the index.
const BAND: i64 = 500;
/// Boxes that are longer or higher than this, as seen from the text, are not callouts.
const MAX_BOX: (i64, i64) = (20_000, 3_000);
/// A text is turned by a multiple of 90 degrees if it is this close, in 0.001 degrees.
const ANGLE_SLACK: i32 = 1_000;

/// [`Area::turn`] of a text that is not turned by a multiple of 90 degrees.
const SLANTED: usize = 4;

/// A rectangle in the directions of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Area {
    /// Quarter turns counter-clockwise. [`SLANTED`] for a text at any other angle, which is not
    /// joined with others; more than that for [`Area::along`].
    turn: usize,
    u0: i64,
    u1: i64,
    v0: i64,
    v1: i64,
}

impl Area {
    fn new(r: SheetRect, turn: usize) -> Area {
        let [x0, y0, x1, y1] = [r.x0, r.y0, r.x1, r.y1].map(|c| c.clamp(-FAR, FAR));
        let (u0, u1, v0, v1) = match turn {
            1 => (-y1, -y0, x0, x1),
            2 => (-x1, -x0, -y1, -y0),
            3 => (y0, y1, -x1, -x0),
            _ => (x0, x1, y0, y1),
        };
        Area { turn, u0, u1, v0, v1 }
    }

    /// The place of a slanted text in its own directions, from the box around it on the sheet. Texts
    /// whose angles are about the same can be compared.
    fn along(r: SheetRect, angle_mdeg: i32, height: i64) -> Area {
        // Whole degrees. The limits between them are not at halves, so that 22.5 degrees is not one.
        let degrees = (i64::from(angle_mdeg.rem_euclid(360_000)) + 130) / 1000 % 360;
        let (sin, cos) = (sine(degrees), sine(degrees + 90));
        let [x0, y0, x1, y1] = [r.x0, r.y0, r.x1, r.y1].map(|c| c.clamp(-FAR, FAR));
        let (x, y) = ((x0 + x1) / 2, (y0 + y1) / 2);
        let (u, v) = ((x * cos - y * sin) / UNIT, (x * sin + y * cos) / UNIT);
        // The box is length * cos + height * sin wide, and the other way around high.
        let length = if cos.abs() >= sin.abs() {
            ((x1 - x0) * UNIT - height * sin.abs()) / cos.abs().max(1)
        } else {
            ((y1 - y0) * UNIT - height * cos.abs()) / sin.abs().max(1)
        };
        let length = length.max(height);
        let turn = SLANTED + 1 + usize::try_from(degrees).unwrap_or(0);
        Area { turn, u0: u - length / 2, u1: u + length / 2, v0: v - height / 2, v1: v + height / 2 }
    }

    fn middle(&self) -> i64 {
        (self.v0 + self.v1) / 2
    }

    fn and(self, o: Area) -> Area {
        Area {
            turn: self.turn,
            u0: self.u0.min(o.u0),
            u1: self.u1.max(o.u1),
            v0: self.v0.min(o.v0),
            v1: self.v1.max(o.v1),
        }
    }

    /// Whether this box is hardly longer than the text in it.
    fn fits_tightly(&self, text: Area, height: i64) -> bool {
        self.u1 - self.u0 <= text.u1 - text.u0 + 3 * height
    }

    fn holds(&self, o: &Area, slack: i64) -> bool {
        self.u0 <= o.u0 + slack && self.u1 >= o.u1 - slack && self.v0 <= o.v0 + slack && self.v1 >= o.v1 - slack
    }
}

/// 1 in the result of [`sine`].
const UNIT: i64 = 100_000;

/// The sine of whole degrees, to about 0.2 %: the formula of Bhaskara I.
fn sine(degrees: i64) -> i64 {
    let d = degrees.rem_euclid(360);
    let (half, sign) = if d < 180 { (d, 1) } else { (d - 180, -1) };
    let p = half * (180 - half);
    sign * 4 * p * UNIT / (40_500 - p)
}

fn turn(angle_mdeg: i32) -> usize {
    let a = angle_mdeg.rem_euclid(360_000);
    let quarter = (a + 45_000) / 90_000;
    if (a - quarter * 90_000).abs() <= ANGLE_SLACK {
        usize::try_from(quarter % 4).unwrap_or(0)
    } else {
        SLANTED
    }
}

/// A text with everything found so far to belong to it.
#[derive(Debug, Clone)]
pub struct Line<'a> {
    area: Area,
    /// Height of the letters, the largest.
    height: i64,
    pieces: Vec<(Gap, &'a str)>,
    /// In reading order.
    pub runs: Vec<&'a TextRun>,
    /// Length of [`Line::text`] in bytes.
    len: usize,
    /// What was drawn on top of each other.
    pub stacked: Option<Reason>,
    /// The smallest and the largest drawn box that fit the line.
    cell: Option<Area>,
    frame: Option<Area>,
    /// In a box of its own.
    pub boxed: bool,
    /// For a frame, whether a compartment has nothing in it that was read.
    pub empty_cell: bool,
    /// For a frame, whether a letter has a circle of its own.
    pub circled_letter: bool,
    /// Begins with a number that is no part of the dimension before it.
    own_number: bool,
    /// For a frame, the place of the line above it in the result of [`continuations`].
    pub above: Option<usize>,
}

impl<'a> Line<'a> {
    /// The tokens, with a bar where a compartment ends.
    pub fn tokens(&self) -> Vec<Token> {
        tokens(self.pieces.iter().copied())
    }

    /// The texts of the runs with a space between them.
    pub fn text(&self) -> String {
        self.runs.iter().map(|r| r.text.untrusted_value().as_str()).collect::<Vec<_>>().join(" ")
    }

    fn ends_in_digit(&self) -> bool {
        self.pieces.last().is_some_and(|(_, t)| t.trim_end().ends_with(|c: char| c.is_ascii_digit()))
    }

    fn begins_with_digit(&self) -> bool {
        self.pieces.first().is_some_and(|(_, t)| t.trim_start().starts_with(|c: char| c.is_ascii_digit()))
    }

    /// The box around all runs.
    pub fn bbox(&self) -> SheetRect {
        let mut boxes = self.runs.iter().map(|r| r.bbox);
        let first = boxes.next().unwrap_or(SheetRect { x0: 0, y0: 0, x1: 0, y1: 0 });
        boxes.fold(first, |a, b| SheetRect {
            x0: a.x0.min(b.x0),
            y0: a.y0.min(b.y0),
            x1: a.x1.max(b.x1),
            y1: a.y1.max(b.y1),
        })
    }

    /// Puts `next` after this line, or gives it back if the text would get too long.
    fn push(&mut self, next: Line<'a>, between: Gap, bar: bool) -> Option<Line<'a>> {
        let len = self.len + 1 + next.len;
        if len > MAX_TEXT_BYTES {
            return Some(next);
        }
        self.len = len;
        if bar {
            self.pieces.push((Gap::Space, "|"));
        }
        self.pieces
            .extend(next.pieces.into_iter().enumerate().map(|(i, (g, t))| (if i == 0 { between } else { g }, t)));
        self.runs.extend(next.runs);
        self.area = self.area.and(next.area);
        self.height = self.height.max(next.height);
        self.stacked = self.stacked.or(next.stacked);
        None
    }
}

/// Finds texts by their place.
struct Index(BTreeMap<(usize, i64), Vec<(i64, usize)>>);

impl Index {
    fn new<'i>(areas: impl Iterator<Item = (usize, &'i Area)>) -> Index {
        let mut bands: BTreeMap<(usize, i64), Vec<(i64, usize)>> = BTreeMap::new();
        for (i, a) in areas.filter(|(_, a)| a.turn != SLANTED) {
            bands.entry((a.turn, a.middle().div_euclid(BAND))).or_default().push((a.u0, i));
        }
        bands.values_mut().for_each(|b| b.sort_unstable());
        Index(bands)
    }

    /// Those with a middle in `v` (and some around it) that begin in `u`.
    fn find(&self, turn: usize, v: (i64, i64), u: (i64, i64)) -> impl Iterator<Item = usize> + '_ {
        let bands = v.0.div_euclid(BAND)..=v.1.div_euclid(BAND);
        let of_band = move |b: i64| {
            let band = self.0.get(&(turn, b)).map_or(&[][..], Vec::as_slice);
            let from = band.partition_point(|(u0, _)| *u0 < u.0);
            band.get(from..).unwrap_or(&[]).iter().take_while(move |(u0, _)| *u0 <= u.1).map(|(_, i)| *i)
        };
        bands.flat_map(of_band).take(MAX_LOOK)
    }
}

/// Joins each line with the nearest one to its right for which `fits` gives a distance.
fn join<'a>(lines: Vec<Line<'a>>, reach: i64, fits: impl Fn(&Line<'a>, &Line<'a>) -> Option<i64>) -> Vec<Line<'a>> {
    let index = Index::new(lines.iter().map(|l| &l.area).enumerate());
    let mut links: Vec<(i64, usize, usize)> = Vec::new();
    for (i, a) in lines.iter().enumerate() {
        let (m, h) = (a.area.middle(), a.height);
        let near = index.find(a.area.turn, (m - h, m + h), (a.area.u0, a.area.u1 + reach * h));
        // A link always goes on in the order of (start, number), so no chain comes back to itself.
        let after = |j: &usize| lines.get(*j).is_some_and(|b| (b.area.u0, *j) > (a.area.u0, i));
        let best = near.filter(after).filter_map(|j| Some((fits(a, lines.get(j)?)?, j))).min();
        links.extend(best.map(|(d, j)| (d, i, j)));
    }
    links.sort_unstable();
    let mut next: BTreeMap<usize, usize> = BTreeMap::new();
    let mut taken: BTreeMap<usize, usize> = BTreeMap::new();
    for (_, i, j) in links {
        if let Entry::Vacant(free) = taken.entry(j) {
            free.insert(i);
            next.insert(i, j);
        }
    }
    let mut slots: Vec<Option<Line<'a>>> = lines.into_iter().map(Some).collect();
    let mut out = Vec::new();
    for start in (0..slots.len()).filter(|i| !taken.contains_key(i)) {
        let mut at = Some(start);
        let mut line: Option<Line<'a>> = None;
        while let Some(i) = at {
            let Some(b) = slots.get_mut(i).and_then(Option::take) else { break };
            line = Some(match line.take() {
                None => b,
                Some(mut a) => {
                    // Letters that touch are one word; texts that lie on each other are not.
                    let (gap, h) = (b.area.u0 - a.area.u1, a.height.min(b.height));
                    let near = gap * 10 >= -h && gap * 5 < h;
                    let bar = matches!((a.cell, b.cell), (Some(x), Some(y)) if x != y);
                    let (cell, frame) = (b.cell, b.frame);
                    let boxed = match cell {
                        _ if is_count(&a) => b.boxed,
                        Some(c) if a.cell == cell => c.fits_tightly(a.area.and(b.area), a.height.max(b.height)),
                        _ => false,
                    };
                    match a.push(b, if near { Gap::None } else { Gap::Space }, bar) {
                        None => {
                            // The next one is compared with the end of the line.
                            (a.cell, a.frame, a.boxed) = (cell, frame, boxed);
                            a
                        }
                        Some(b) => {
                            out.push(a);
                            b
                        }
                    }
                }
            });
            at = next.get(&i).copied();
        }
        out.extend(line);
    }
    out
}

/// What a text can be in a stack.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    /// A deviation; `true` with a sign.
    Deviation(bool),
    /// A limit: the tokens before the number, and the number.
    Limit(Vec<Tok>, Number),
}

fn part(line: &Line<'_>) -> Option<Part> {
    let all = line.tokens();
    let toks: Vec<&Tok> = all.iter().map(|t| &t.tok).collect();
    let toks = match toks.as_slice() {
        [rest @ .., Tok::Degree | Tok::Inch] => rest,
        [rest @ .., Tok::Word(w)] if w.eq_ignore_ascii_case("mm") => rest,
        all => all,
    };
    match toks {
        [Tok::Plus | Tok::Minus, Tok::Number(_)] => Some(Part::Deviation(true)),
        [Tok::Number(n)] if n.is_zero() => Some(Part::Deviation(false)),
        [before @ .., Tok::Number(n)] if n.has_point() && before.len() <= 2 => {
            let prefix = |t: &&Tok| matches!(t, Tok::Diameter) || matches!(t, Tok::Word(w) if w == "R" || w == "S");
            before.iter().all(prefix).then(|| Part::Limit(before.iter().map(|t| (*t).clone()).collect(), n.clone()))
        }
        _ => None,
    }
}

/// Whether `a` on top of `b` reads as two deviations or two limits of one dimension.
fn stack(a: &Part, b: &Part) -> Option<Reason> {
    match (a, b) {
        (Part::Deviation(x), Part::Deviation(y)) if *x || *y => Some(Reason::StackedTolerance),
        // The upper limit is on top, and the two are close to each other. Two numbers that are not, such as
        // rows of a table, must not become a tolerance.
        (Part::Limit(p, x), Part::Limit(q, y)) if p == q || q.is_empty() => {
            (close_to(x, y) && above(x, y)).then_some(Reason::StackedLimits)
        }
        _ => None,
    }
}

/// Puts two texts on top of each other together.
fn stacks<'a>(lines: Vec<Line<'a>>) -> Vec<Line<'a>> {
    let parts: Vec<Option<Part>> = lines.iter().map(part).collect();
    let known = lines.iter().map(|l| &l.area).enumerate().filter(|(i, _)| matches!(parts.get(*i), Some(Some(_))));
    let index = Index::new(known);
    let below = |i: usize| -> Option<(usize, Reason)> {
        let (a, p) = (lines.get(i)?, parts.get(i)?.as_ref()?);
        let (m, h) = (a.area.middle(), a.height);
        let found = index.find(a.area.turn, (m, m + 3 * h), (a.area.u0 - 4 * h, a.area.u1)).filter_map(|j| {
            let (b, q) = (lines.get(j)?, parts.get(j)?.as_ref()?);
            let gap = b.area.v0 - a.area.v1;
            let aligned = (a.area.u0 - b.area.u0).abs().min((a.area.u1 - b.area.u1).abs()) * 2 <= h;
            let same_size = (a.height - b.height).abs() * 5 <= h;
            let close = gap * 10 >= -4 * h && gap * 10 <= 6 * h;
            (j != i && aligned && same_size && close).then(|| Some((gap, j, stack(p, q)?)))?
        });
        found.min().map(|(_, j, r)| (j, r))
    };
    let links: BTreeMap<usize, (usize, Reason)> = (0..lines.len()).filter_map(|i| Some((i, below(i)?))).collect();
    let mut above: BTreeMap<usize, usize> = BTreeMap::new();
    for (j, _) in links.values() {
        *above.entry(*j).or_default() += 1;
    }
    let mut slots: Vec<Option<Line<'a>>> = lines.into_iter().map(Some).collect();
    for (i, (j, reason)) in &links {
        // Three in a column are a table, or at least not a pair.
        if above.contains_key(i) || links.contains_key(j) || above.get(j) != Some(&1) {
            continue;
        }
        let (Some(mut a), Some(mut b)) =
            (slots.get_mut(*i).and_then(Option::take), slots.get_mut(*j).and_then(Option::take))
        else {
            continue;
        };
        if *reason == Reason::StackedLimits {
            a.pieces.push((Gap::Space, "/"));
            // The second `Ø` says nothing new.
            let text = b.pieces.iter().map(|(_, t)| *t).collect::<Vec<_>>();
            if let [one] = text.as_slice() {
                let digits = one.find(|c: char| c.is_ascii_digit() || c == '.').and_then(|at| one.get(at..));
                b.pieces = vec![(Gap::Space, digits.unwrap_or(one))];
            }
        }
        match a.push(b, Gap::Space, false) {
            None => a.stacked = Some(*reason),
            Some(b) => {
                if let Some(s) = slots.get_mut(*j) {
                    *s = Some(b);
                }
            }
        }
        if let Some(s) = slots.get_mut(*i) {
            *s = Some(a);
        }
    }
    slots.into_iter().flatten().collect()
}

/// The drawn boxes that could be around a text, by direction of the text.
struct Boxes {
    areas: Vec<Area>,
    /// For each band that a box touches, the boxes by where they begin.
    bands: BTreeMap<(usize, i64), Vec<(i64, usize)>>,
}

impl Boxes {
    fn new(frame_boxes: &[SheetRect]) -> Boxes {
        let turned = frame_boxes.iter().flat_map(|b| (0..4).map(|turn| Area::new(*b, turn)));
        let areas: Vec<Area> = turned.filter(|a| a.u1 - a.u0 <= MAX_BOX.0 && a.v1 - a.v0 <= MAX_BOX.1).collect();
        let mut bands: BTreeMap<(usize, i64), Vec<(i64, usize)>> = BTreeMap::new();
        for (i, a) in areas.iter().enumerate() {
            for band in a.v0.div_euclid(BAND)..=a.v1.div_euclid(BAND) {
                bands.entry((a.turn, band)).or_default().push((a.u0, i));
            }
        }
        bands.values_mut().for_each(|b| b.sort_unstable());
        Boxes { areas, bands }
    }

    /// The smallest and the largest box around a text that are about as high as one line.
    fn around(&self, a: &Area, h: i64) -> Option<(Area, Area)> {
        let band = self.bands.get(&(a.turn, a.middle().div_euclid(BAND)))?;
        let end = band.partition_point(|(u0, _)| *u0 <= a.u0 + h / 10);
        let most = (3 * h).max(a.v1 - a.v0 + 2 * h);
        let near = band.get(..end).unwrap_or(&[]).iter().rev().take(MAX_LOOK_BOXES);
        let fitting: Vec<(i64, Area)> = near
            .filter_map(|(_, i)| self.areas.get(*i))
            .filter(|b| b.holds(a, h / 10) && b.v1 - b.v0 <= most)
            .map(|b| ((b.u1 - b.u0) * (b.v1 - b.v0), *b))
            .collect();
        let order = |(size, b): &&(i64, Area)| (*size, b.u0, b.v0, b.u1);
        Some((fitting.iter().min_by_key(order)?.1, fitting.iter().max_by_key(order)?.1))
    }

    /// Whether a frame has a letter with a box of its own that is lower than the one around another text. It is
    /// the circle of a modifier: `B Ⓜ` with a drawn circle is not the datums B and M.
    fn circled_letter(&self, line: &Line<'_>) -> bool {
        let boxes = line.runs.iter().map(|r| {
            let letter = r.text.untrusted_value().as_str().trim().chars().count() == 1;
            let around = self.around(&Area::new(r.bbox, line.area.turn), line.height);
            (letter, around.map(|(b, _)| b.v1 - b.v0))
        });
        let boxes: Vec<(bool, Option<i64>)> = boxes.collect();
        let lower = |h: i64| boxes.iter().any(|(_, other)| other.is_none_or(|o| h * 10 < o * 9));
        boxes.iter().any(|(letter, h)| *letter && h.is_some_and(lower))
    }

    /// Whether a frame has a compartment without a text: between two texts, or after the last one. Letters
    /// that are drawn as lines or as an image are not in the text.
    fn empty_cell(&self, line: &Line<'_>) -> bool {
        let (a, h) = (&line.area, line.height);
        let Some(band) = self.bands.get(&(a.turn, a.middle().div_euclid(BAND))) else { return false };
        let end = band.partition_point(|(u0, _)| *u0 <= a.u1 + MOST_CELL * h);
        let near = band.get(..end).unwrap_or(&[]).iter().rev().take(MAX_LOOK_BOXES);
        let around: Vec<&Area> = near
            .filter_map(|(_, i)| self.areas.get(*i))
            .filter(|b| b.v0 <= a.middle() && b.v1 >= a.middle() && b.u1 >= a.u0 - h)
            .filter(|b| (h..=3 * h).contains(&(b.v1 - b.v0)))
            .collect();
        // What is lower than the frame is, for example, the circle of a modifier.
        let height = around.iter().map(|b| b.v1 - b.v0).max().unwrap_or(0);
        let around: Vec<&Area> = around.into_iter().filter(|b| (b.v1 - b.v0) * 10 >= height * 9).collect();
        // Boxes and the lines between them, which are boxes without a width.
        let slack = 3 * h / 10;
        let mut walls: Vec<i64> = around.iter().flat_map(|b| [b.u0, b.u1]).collect();
        walls.sort_unstable();
        walls.dedup_by(|b, a| *b - *a <= slack);
        let mut texts: Vec<(i64, i64)> =
            line.runs.iter().map(|r| Area::new(r.bbox, a.turn)).map(|r| (r.u0, r.u1)).collect();
        texts.sort_unstable();
        let mut gaps: Vec<(i64, i64)> = Vec::new();
        let mut last = a.u0;
        for (u0, u1) in texts {
            if u0 > last {
                gaps.push((last, u0));
            }
            last = last.max(u1);
        }
        let between = |from: i64, to: i64| walls.iter().filter(|w| (from - slack..=to + slack).contains(*w)).count();
        if gaps.iter().any(|(from, to)| between(*from, *to) > 1) {
            return true;
        }
        let mut after = walls.iter().filter(|w| **w >= last - slack);
        if let (Some(w1), Some(w2)) = (after.next(), after.next()) {
            let is = |u: i64, w: i64| (u - w).abs() <= slack;
            let cell = around.iter().any(|b| is(b.u0, *w1) && is(b.u1, *w2));
            let whole = around.iter().any(|b| b.u0 < last && b.u1 >= *w2 - slack);
            let line_at = |w: i64| around.iter().any(|b| is(b.u0, w) && is(b.u1, w));
            if w2 - w1 <= MOST_CELL * h && (cell || whole || (line_at(*w1) && line_at(*w2))) {
                return true;
            }
        }
        // A frame without the lines between its compartments: only the space shows it.
        let whole = around.iter().find(|b| b.u0 <= a.u0 + slack && b.u1 >= a.u1 - slack);
        whole.is_some_and(|b| {
            let lines_inside = walls.iter().any(|w| *w > b.u0 + slack && *w < b.u1 - slack);
            let wide = |gap: i64, tenths: i64| gap * 10 > tenths * h;
            !lines_inside && (wide(b.u1 - last, 22) || gaps.iter().any(|(from, to)| wide(to - from, 28)))
        })
    }
}

/// Whether the line is the count before a dimension, such as `4X`.
fn is_count(line: &Line<'_>) -> bool {
    if line.len > 8 {
        return false;
    }
    let t = line.tokens();
    matches!(t.as_slice(), [n, x] if matches!(n.tok, Tok::Number(_)) && (x.tok == Tok::Times || x.word().as_deref() == Some("X")))
}

/// The lines of a sheet. Every run is in exactly one of them.
pub fn lines(map: &DrawingTextMap) -> Vec<Line<'_>> {
    let single = |r| -> Line<'_> {
        let r: &TextRun = r;
        let height = if r.font_h_cmm > 0 { r.font_h_cmm } else { r.bbox.height() };
        Line {
            area: Area::new(r.bbox, turn(r.angle_mdeg)),
            height: height.clamp(1, MAX_HEIGHT),
            pieces: vec![(Gap::Space, r.text.untrusted_value().as_str())],
            runs: vec![r],
            len: r.text.untrusted_value().len(),
            stacked: None,
            cell: None,
            frame: None,
            boxed: false,
            empty_cell: false,
            circled_letter: false,
            own_number: false,
            above: None,
        }
    };
    let level = |a: &Line<'_>, b: &Line<'_>, per_cent: i64| {
        (a.area.middle() - b.area.middle()).abs() * 100 <= per_cent * a.height.max(b.height)
    };
    // Words that the file holds in several pieces.
    let words = join(map.runs.iter().map(single).collect(), 1, |a, b| {
        let (gap, h) = (b.area.u0 - a.area.u1, a.height);
        let same = (a.height - b.height).abs() * 10 <= h && level(a, b, 15);
        (same && gap * 10 >= -2 * h && gap * 10 <= 3 * h).then_some(gap.abs())
    });
    let mut parts = stacks(words);
    let boxes = Boxes::new(&map.frame_boxes);
    for p in &mut parts {
        p.own_number = p.begins_with_digit() && !goes_on(&p.tokens());
        if let Some((cell, frame)) = boxes.around(&p.area, p.height) {
            (p.cell, p.frame, p.boxed) = (Some(cell), Some(frame), cell.fits_tightly(p.area, p.height));
        }
    }
    // Compartments of one frame may be far apart, other things may not.
    let mut lines = join(parts, 5, |a, b| {
        let (gap, h) = (b.area.u0 - a.area.u1, a.height.max(b.height));
        let touching = matches!((a.cell, b.cell), (Some(x), Some(y)) if (y.u0 - x.u1).abs() * 10 <= 3 * h && x.v0 < y.v1 && y.v0 < x.v1);
        let together = touching || (a.frame.is_some() && a.frame == b.frame);
        // `12.5` and `30.0` are two dimensions, also if there is little space between them.
        if !together && a.ends_in_digit() && b.own_number {
            return None;
        }
        let sizes = a.height * 5 >= b.height * 2 && b.height * 5 >= a.height * 2;
        let most = if together { 50 } else { 12 };
        (sizes && level(a, b, 35) && gap * 10 >= -3 * h && gap * 10 <= most * h).then_some(gap.abs())
    });
    for l in &mut lines {
        if l.tokens().iter().any(|t| matches!(t.tok, Tok::Symbol(_))) {
            (l.empty_cell, l.circled_letter) = (boxes.empty_cell(l), boxes.circled_letter(l));
        }
    }
    lines
}

/// Puts a line that goes on with the hole of the line above it, such as `⌴ Ø11 ↧ 6.8` under
/// `4X Ø6.6 THRU`, to that line, and notes the line above each frame. Sorts by place: from the top of
/// the sheet to the bottom, then from left to right.
pub fn continuations<'a>(lines: Vec<Line<'a>>) -> Vec<Line<'a>> {
    let index = Index::new(lines.iter().map(|l| &l.area).enumerate());
    let above = |i: usize, b: &Line<'a>| {
        let (m, h) = (b.area.middle(), b.height);
        let near = index.find(b.area.turn, (m - 4 * h, m - h / 2), (b.area.u0 - 20 * h, b.area.u1));
        near.filter_map(|j| {
            let a = lines.get(j)?;
            let gap = b.area.v0 - a.area.v1;
            // They begin at the same place, or one is centred under the other.
            let begin = (a.area.u0 - b.area.u0).abs() <= 2 * h;
            let centred = (a.area.u0 + a.area.u1 - b.area.u0 - b.area.u1).abs() <= 2 * h;
            (j != i && (begin || centred) && gap * 10 >= -3 * h && gap <= 2 * h && a.area.middle() < m)
                .then_some((gap, j))
        })
        .min()
        .map(|(_, j)| j)
    };
    let mut goes_on: BTreeMap<usize, usize> = BTreeMap::new();
    let mut under: BTreeMap<usize, usize> = BTreeMap::new();
    // `↧ 12` under a length is not its depth.
    let of_hole = |j: &usize| {
        let tokens = lines.get(*j).map(Line::tokens).unwrap_or_default();
        let thread = matches!(tokens.first().map(|t| &t.tok), Some(Tok::Word(w)) if w == "M");
        let hole = |t: &Token| {
            matches!(t.tok, Tok::Diameter | Tok::Feature | Tok::Depth)
                || t.word().is_some_and(|w| ["M", "DIA", "DRILL", "UNC", "UNF", "UNEF"].contains(&w.as_str()))
        };
        thread || tokens.iter().any(hole)
    };
    for (i, l) in lines.iter().enumerate() {
        match l.tokens().first().map(|t| &t.tok) {
            Some(Tok::Depth | Tok::Feature) => goes_on.extend(above(i, l).filter(of_hole).map(|j| (i, j))),
            Some(Tok::Symbol(_)) => under.extend(above(i, l).map(|j| (i, j))),
            _ => {}
        }
    }
    // The line that each chain of continuations begins with. Each step goes up, so from the top down
    // the line above is already known.
    let mut down: Vec<usize> = goes_on.keys().copied().collect();
    down.sort_by_key(|i| lines.get(*i).map(|l| l.area.middle()));
    let mut begin: BTreeMap<usize, usize> = BTreeMap::new();
    for i in down {
        if let Some(j) = goes_on.get(&i) {
            begin.insert(i, begin.get(j).copied().unwrap_or(*j));
        }
    }
    let first = |i: usize| begin.get(&i).copied().unwrap_or(i);
    let mut order: Vec<usize> = (0..lines.len()).collect();
    order.sort_by_key(|i| lines.get(*i).map(|l| (first(*i), goes_on.contains_key(i), l.area.v0, *i)));
    let heads: BTreeMap<usize, usize> = under.iter().map(|(i, j)| (*i, first(*j))).collect();

    let mut slots: Vec<Option<Line<'a>>> = lines.into_iter().map(Some).collect();
    let mut out: Vec<(usize, Line<'a>)> = Vec::new();
    for i in order {
        let Some(line) = slots.get_mut(i).and_then(Option::take) else { continue };
        match out.last_mut() {
            Some((_, head)) if goes_on.contains_key(&i) => {
                if let Some(line) = head.push(line, Gap::Space, false) {
                    out.push((i, line));
                }
            }
            _ => out.push((i, line)),
        }
    }
    out.sort_by_key(|(_, l)| {
        let b = l.bbox();
        (b.y0, b.x0, l.runs.first().map(|r| r.id))
    });
    let place: BTreeMap<usize, usize> = out.iter().enumerate().map(|(n, (i, _))| (*i, n)).collect();
    out.into_iter()
        .map(|(i, mut l)| {
            l.above = heads.get(&i).and_then(|j| place.get(j)).copied();
            l
        })
        .collect()
}

/// Two lines next to each other.
pub struct Near {
    pub lines: (usize, usize),
    /// Hardly any space between them, as between the two limits of one dimension.
    pub touching: bool,
}

/// The lines that stand right above, below or beside each other, as seen from the text.
pub fn neighbours(lines: &[Line<'_>]) -> Vec<Near> {
    let area = |l: &Line<'_>| match l.runs.first() {
        Some(run) if l.area.turn == SLANTED => Area::along(run.bbox, run.angle_mdeg, l.height),
        _ => l.area,
    };
    let areas: Vec<Area> = lines.iter().map(area).collect();
    let index = Index::new(areas.iter().enumerate());
    let mut out = Vec::new();
    for (i, (a, line)) in areas.iter().zip(lines).enumerate() {
        // Of two such lines one begins within the length of the other.
        let (h, u) = (line.height, (a.u0, a.u1 + 2 * line.height));
        for j in index.find(a.turn, (a.v0 - 2 * h, a.v1 + 2 * h), u) {
            let (Some(b), Some(other)) = (areas.get(j), lines.get(j)) else { continue };
            if (b.u0, j) <= (a.u0, i) {
                continue;
            }
            let h = h.max(other.height);
            let beside = b.u0 - a.u1;
            let between = a.v0.max(b.v0) - a.v1.min(b.v1);
            if (beside < 0 && between <= h) || (between < 0 && beside <= 2 * h) {
                out.push(Near { lines: (i, j), touching: between * 10 <= 6 * h });
            }
        }
    }
    out
}
