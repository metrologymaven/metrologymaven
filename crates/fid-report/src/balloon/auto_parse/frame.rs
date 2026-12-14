//! Feature control frames as they are drawn: the compartments between the lines, compared with what was
//! read. A letter or a modifier that the file draws as lines is in no text, so the text alone may look
//! complete: `⌖ Ø0.5 A C` with an empty compartment, or `Ø0.5` without its drawn `Ⓜ`.

use super::layout::{Area, Line};
use super::token::{tokens, Gap, Tok};
use crate::balloon::auto_text::{PageKind, SheetRect, SheetSegment};
use std::collections::BTreeMap;

/// What a sheet has besides its texts.
#[derive(Debug, Clone, Copy)]
pub struct Drawn<'a> {
    pub segments: &'a [SheetSegment],
    /// The places of the words of each text that has more than one, by the ID of the text. Between them
    /// something can be drawn.
    pub words: &'a BTreeMap<u32, Vec<SheetRect>>,
    /// Whether these are all. If not, no frame is certain.
    pub complete: bool,
}

/// What is drawn around the texts of a frame, as seen from them.
pub struct Near {
    /// Level lines above, below and between the texts.
    level: Vec<Area>,
    /// All lines from the beginning to the end of the row.
    all: Vec<Area>,
}

/// Most lines looked at for one frame. With more, such as a frame on a hatched area, it is not certain.
const MAX_STROKES: usize = 2_048;
/// Most lines that are kept for the frames of a sheet together.
const MAX_KEPT: usize = 2_000_000;
/// A frame reaches at most this many letter heights beyond its first or last text.
const LONGEST: i64 = 60;
/// Most comparisons of a line with a frame on one sheet.
const MAX_WORK: usize = 50_000_000;
/// Height of a band of the sheet, in which frames are looked up.
const BAND: i64 = 1_000;

/// How far the two sides of a line may be apart.
fn thin(h: i64) -> i64 {
    (h / 10).max(2)
}

/// Whether a line goes along the text.
fn is_level(s: &Area, h: i64) -> bool {
    s.v1 - s.v0 <= thin(h)
}

/// Whether it is longer than a stroke of a letter, so that it can be an edge. The height of a font is more than
/// the one of its letters, so the edge of a single compartment can be shorter.
fn is_long(s: &Area, h: i64) -> bool {
    s.u1 - s.u0 > h
}

fn texts(line: &Line<'_>) -> Vec<Area> {
    line.runs.iter().map(|r| Area::new(r.bbox, line.area.turn)).collect()
}

/// For each frame what is drawn around it. `None` if the lines are not all known.
pub fn near(frames: &[&Line<'_>], drawn: Drawn<'_>) -> Vec<Option<Near>> {
    if !drawn.complete {
        return frames.iter().map(|_| None).collect();
    }
    let grown = |a: Area, along: i64, across: i64| Area {
        turn: a.turn,
        u0: a.u0.saturating_sub(along),
        u1: a.u1.saturating_add(along),
        v0: a.v0.saturating_sub(across),
        v1: a.v1.saturating_add(across),
    };
    let height = |i: usize| frames.get(i).map_or(0, |f| f.height);
    // First the lines that can be the upper or lower edge of a row, then the short ones that go on with them.
    // They say how far the row goes, so that what is drawn beside it does not count.
    let reach = |f: &&Line<'_>| Some(grown(f.area, LONGEST * f.height, 3 * f.height));
    let reach: Vec<Option<Area>> = frames.iter().map(reach).collect();
    let mut level = lines_in(&reach, drawn.segments.iter(), |i, s| is_level(s, height(i)) && is_long(s, height(i)));
    let edges: Vec<Option<Edges>> =
        frames.iter().zip(&level).map(|(f, level)| Edges::new(&texts(f), level.as_ref()?, f.height)).collect();
    let is_short = |i: usize, s: &Area| {
        let h = height(i);
        let on_edge = edges.get(i).and_then(Option::as_ref).is_some_and(|e| e.has(s, h));
        on_edge && is_level(s, h) && !is_long(s, h) && (s.u1 - s.u0) * 10 >= h
    };
    let at_edges = reach.iter().zip(&edges).map(|(r, e)| match e {
        Some(e) => r.map(|r| grown(Area { v0: e.top, v1: e.bottom, ..r }, 0, r.v1 - r.v0)),
        None => *r,
    });
    let at_edges: Vec<Option<Area>> = at_edges.collect();
    let highest = frames.iter().map(|f| f.height).max().unwrap_or(0);
    let short =
        drawn.segments.iter().filter(|s| s.x0.abs_diff(s.x1).max(s.y0.abs_diff(s.y1)) <= highest.unsigned_abs());
    for (level, short) in level.iter_mut().zip(lines_in(&at_edges, short, is_short)) {
        *level = level.take().zip(short).map(|(level, short)| [level, short].concat());
    }
    let rows = frames.iter().zip(&level).map(|(f, level)| {
        let (texts, h) = (texts(f), f.height);
        let row = Edges::new(&texts, level.as_ref()?, h).map(|e| {
            let (u0, u1) = e.reach(&f.area, h);
            Area { turn: f.area.turn, u0, u1, v0: e.top, v1: e.bottom }
        });
        Some(grown(row.unwrap_or(f.area), h, h / 2))
    });
    let rows: Vec<Option<Area>> = rows.collect();
    let all = lines_in(&rows, drawn.segments.iter(), |_, _| true);
    level.into_iter().zip(all).map(|(level, all)| Some(Near { level: level?, all: all? })).collect()
}

/// The lines in each of the areas that `keep` takes. `None` for an area with too many of them.
fn lines_in<'s>(
    areas: &[Option<Area>],
    segments: impl Iterator<Item = &'s SheetSegment>,
    keep: impl Fn(usize, &Area) -> bool,
) -> Vec<Option<Vec<Area>>> {
    let unknown = || areas.iter().map(|_| None).collect();
    let rects: Vec<Option<SheetRect>> = areas.iter().map(|a| a.map(|a| a.rect())).collect();
    let band = |y: i64| y.div_euclid(BAND);
    let mut bands: BTreeMap<i64, Vec<usize>> = BTreeMap::new();
    for (i, r) in rects.iter().enumerate().filter_map(|(i, r)| Some((i, (*r)?))) {
        // Letters are at most 50 mm high. A text that is longer than any sheet is in no frame.
        for b in band(r.y0)..=band(r.y1).min(band(r.y0).saturating_add(1_000)) {
            bands.entry(b).or_default().push(i);
        }
    }
    let mut out: Vec<Option<Vec<Area>>> = areas.iter().map(|a| a.map(|_| Vec::new())).collect();
    let (mut work, mut kept) = (0_usize, 0_usize);
    for s in segments {
        let r = SheetRect { x0: s.x0.min(s.x1), y0: s.y0.min(s.y1), x1: s.x0.max(s.x1), y1: s.y0.max(s.y1) };
        for (b, here) in bands.range(band(r.y0)..=band(r.y1)) {
            work += here.len();
            if work > MAX_WORK || kept > MAX_KEPT {
                return unknown();
            }
            for i in here {
                let (Some(Some(q)), Some(Some(a)), Some(found)) = (rects.get(*i), areas.get(*i), out.get_mut(*i))
                else {
                    continue;
                };
                // A line through several bands counts in the first one that it shares with the area.
                let first = *b == band(r.y0).max(band(q.y0));
                let meet = r.x0 <= q.x1 && r.x1 >= q.x0 && r.y0 <= q.y1 && r.y1 >= q.y0;
                if !first || !meet {
                    continue;
                }
                let line = Area::new(r, a.turn);
                if keep(*i, &line) {
                    match found {
                        Some(v) if v.len() < MAX_STROKES => {
                            v.push(line);
                            kept += 1;
                        }
                        _ => *found = None,
                    }
                }
            }
        }
    }
    out
}

/// Parts of a way, joined where they overlap, in their order.
struct Parts(Vec<(i64, i64)>);

impl Parts {
    fn new(parts: impl Iterator<Item = (i64, i64)>) -> Parts {
        let mut parts: Vec<(i64, i64)> = parts.collect();
        parts.sort_unstable();
        parts.dedup_by(|b, a| {
            let joined = b.0 <= a.1;
            if joined {
                a.1 = a.1.max(b.1);
            }
            joined
        });
        Parts(parts)
    }

    /// Whether they cover at least four fifths of the way from `from` to `to`.
    fn cover(&self, from: i64, to: i64) -> bool {
        let first = self.0.partition_point(|(_, b)| *b <= from);
        let here = self.0.get(first..).unwrap_or(&[]).iter().take_while(|(a, _)| *a < to);
        let sum: i64 = here.map(|(a, b)| *b.min(&to) - *a.max(&from)).sum();
        sum * 5 >= (to - from) * 4
    }

    /// The way from its beginning to its end, with all parts that go on from it.
    fn go_on(&self, (mut from, mut to): (i64, i64), gap: i64) -> (i64, i64) {
        for (a, b) in self.0.iter().filter(|(_, b)| *b >= from) {
            if *a <= to + gap {
                to = to.max(*b);
            }
        }
        for (a, b) in self.0.iter().rev() {
            if *b >= from - gap && *a <= to {
                from = from.min(*a);
                to = to.max(*b);
            }
        }
        (from, to)
    }
}

/// The level lines that bound a row above and below.
struct Edges {
    top: i64,
    bottom: i64,
    parts: [Parts; 2],
}

impl Edges {
    /// The next lines above and below the middle of each text. A row ends at the first of them, also if it
    /// shares an outer box with the row above or below it.
    fn new(texts: &[Area], level: &[Area], h: i64) -> Option<Edges> {
        let next = |t: &Area, above: bool| {
            let (u, v) = ((t.u0 + t.u1) / 2, t.middle());
            let over = level.iter().filter(|s| is_long(s, h) && s.u0 <= u && s.u1 >= u).map(|s| s.middle());
            let away = over.map(|s| if above { v - s } else { s - v }).filter(|d| *d * 3 > h && *d * 2 <= 5 * h).min();
            away.map(|d| if above { v - d } else { v + d })
        };
        let top = texts.iter().filter_map(|t| next(t, true)).max()?;
        let bottom = texts.iter().filter_map(|t| next(t, false)).min()?;
        let parts = [top, bottom].map(|v| {
            let edge = level.iter().filter(|s| (s.middle() - v).abs() <= 2 * thin(h));
            Parts::new(edge.map(|s| (s.u0, s.u1)))
        });
        Some(Edges { top, bottom, parts })
    }

    /// Whether a line lies on one of them.
    fn has(&self, s: &Area, h: i64) -> bool {
        [self.top, self.bottom].iter().any(|v| (s.middle() - v).abs() <= 2 * thin(h))
    }

    /// How far each edge goes on from a place, across gaps of up to a third of a letter height.
    fn go_on(&self, from: (i64, i64), h: i64) -> [(i64, i64); 2] {
        [0, 1].map(|i| self.parts.get(i).map_or(from, |p| p.go_on(from, h / 3)))
    }

    /// From where to where one of them goes.
    fn reach(&self, from: &Area, h: i64) -> (i64, i64) {
        let [a, b] = self.go_on((from.u0, from.u1), h);
        (a.0.min(b.0), a.1.max(b.1))
    }
}

/// The row of compartments that a text stands in.
struct Row {
    top: i64,
    bottom: i64,
    /// Where it begins and ends.
    u: (i64, i64),
    /// The lines that bound the compartments, from the first to the last, each with its width.
    walls: Vec<(i64, i64)>,
    /// The lines from edge to edge themselves. A wall can be two of them, with a space between.
    uprights: Vec<(i64, i64)>,
}

/// What is drawn around the texts of a line.
enum Around {
    Nothing,
    /// Lines above and below, but no compartments between them, or a last one that is not closed.
    Unclear,
    Row(Row),
}

fn around(texts: &[Area], near: &Near, h: i64) -> Around {
    let thin = thin(h);
    let Some(edges) = Edges::new(texts, &near.level, h) else { return Around::Nothing };
    let (top, bottom) = (edges.top, edges.bottom);

    let upright = |s: &&Area| s.u1 - s.u0 <= thin && s.v0 < bottom && s.v1 > top;
    let mut upright: Vec<&Area> = near.all.iter().filter(upright).collect();
    upright.sort_by_key(|s| (s.u0, s.u1, s.v0, s.v1));
    // Only lines from edge to edge are a wall, whether of one piece or of several. What else is drawn beside
    // one, such as a circle or a letter, is none.
    let mut columns: Vec<Vec<&Area>> = Vec::new();
    for s in upright {
        match columns.last_mut() {
            Some(c) if c.first().is_some_and(|first| s.u0 - first.u0 <= thin) => c.push(s),
            _ => columns.push(vec![s]),
        }
    }
    let whole = |c: &Vec<&Area>| {
        let whole = Parts::new(c.iter().map(|s| (s.v0, s.v1))).cover(top, bottom);
        let ends = (c.iter().map(|s| s.u0).min()?, c.iter().map(|s| s.u1).max()?);
        whole.then_some(ends)
    };
    let uprights: Vec<(i64, i64)> = columns.iter().filter_map(whole).collect();
    // Two of them close to each other are the sides of a thick line, or of two boxes side by side.
    let mut walls: Vec<(i64, i64)> = Vec::new();
    for (u0, u1) in &uprights {
        match walls.last_mut() {
            Some(w) if (u0 - w.1) * 10 <= 3 * h => w.1 = w.1.max(*u1),
            _ => walls.push((*u0, *u1)),
        }
    }

    // Compartments side by side, each with a line above and below it.
    let mut rows: Vec<Vec<(i64, i64)>> = Vec::new();
    for pair in walls.windows(2) {
        let [a, b] = pair else { continue };
        if !edges.parts.iter().all(|e| e.cover(a.1, b.0)) {
            continue;
        }
        match rows.last_mut() {
            Some(r) if r.last() == Some(a) => r.push(*b),
            _ => rows.push(vec![*a, *b]),
        }
    }
    let rows = rows.into_iter().filter_map(|walls| {
        let u = (walls.first()?.0, walls.last()?.1);
        let inside = texts.iter().filter(|t| (u.0..=u.1).contains(&((t.u0 + t.u1) / 2))).count();
        (inside > 0).then(|| (inside, Row { top, bottom, u, walls, uprights: uprights.clone() }))
    });
    let Some((_, row)) = rows.max_by_key(|(inside, _)| *inside) else { return Around::Unclear };
    // If both edges go on, there is another compartment that nothing closes. If one does and there is a wall
    // further on, the other one has a gap.
    let [a, b] = edges.go_on(row.u, h);
    let goes_on = |before: i64, after: i64| (row.u.0 - before).max(after - row.u.1) * 2 > h;
    let more = || walls.iter().any(|w| w.1 < row.u.0 || w.0 > row.u.1);
    if goes_on(a.0.max(b.0), a.1.min(b.1)) || (goes_on(a.0.min(b.0), a.1.max(b.1)) && more()) {
        return Around::Unclear;
    }
    Around::Row(row)
}

/// The compartments of the row that a text stands in, and the row as a whole, as boxes. A frame can be drawn
/// with single lines, and then no path of the file is a box.
pub fn boxes(line: &Line<'_>, near: &Near) -> Vec<Area> {
    let Around::Row(row) = around(&texts(line), near, line.height) else { return Vec::new() };
    let area = |u0: i64, u1: i64| Area { turn: line.area.turn, u0, u1, v0: row.top, v1: row.bottom };
    let mut out: Vec<Area> = row.walls.windows(2).filter_map(|w| Some(area(w.first()?.1, w.last()?.0))).collect();
    out.push(area(row.u.0, row.u.1));
    out
}

/// Whether the frames of a line were read as they are drawn: `compartments` of them, with nothing else in
/// them. A frame without any line around it can be in a picture, where nobody knows its lines.
pub fn as_drawn(line: &Line<'_>, compartments: usize, near: &Near, drawn: Drawn<'_>, page: PageKind) -> bool {
    let (a, h) = (&line.area, line.height);
    let thin = thin(h);
    let centre = |s: &Area| ((s.u0 + s.u1) / 2, s.middle());
    // Letters can be drawn over their own text, but not in the space between two words. Where the words of a
    // text are is not known for a candidate, and then none of it counts.
    let words = line.runs.iter().flat_map(|r| match drawn.words.get(&r.id) {
        Some(words) => words.clone(),
        None if r.text.untrusted_value().as_str().contains(char::is_whitespace) => Vec::new(),
        None => vec![r.bbox],
    });
    let words: Vec<Area> = words.map(|w| Area::new(w, a.turn)).collect();
    let in_text = |s: &Area| {
        let (u, v) = centre(s);
        words.iter().any(|t| t.u0 - thin <= u && u <= t.u1 + thin && t.v0 - thin <= v && v <= t.v1 + thin)
    };
    // Without lines between them, characters must separate the compartments.
    let by_bars = || {
        let all = line.runs.iter().flat_map(|r| tokens([(Gap::Space, r.text.untrusted_value().as_str())]));
        let bars: Vec<bool> = all.map(|t| t.tok == Tok::Bar).collect();
        let first = bars.iter().position(|b| !b).unwrap_or(0);
        let last = bars.iter().rposition(|b| !b).unwrap_or(0);
        bars.iter().take(last).skip(first).filter(|b| **b).count() + 1
    };
    match around(&texts(line), near, h) {
        Around::Unclear => false,
        Around::Nothing => {
            let other = |s: &Area| {
                let (u, v) = centre(s);
                a.u0 < u && u < a.u1 && a.v0 + thin < v && v < a.v1 - thin && !in_text(s)
            };
            page == PageKind::Vector && by_bars() == compartments && !near.all.iter().any(other)
        }
        Around::Row(row) => {
            let cells = match row.walls.len() - 1 {
                1 => by_bars(),
                n => n,
            };
            let of_wall = |s: &Area| row.uprights.iter().any(|w| w.0 <= s.u0 && s.u1 <= w.1);
            let other = |s: &Area| {
                let (u, v) = centre(s);
                row.u.0 < u && u < row.u.1 && row.top + thin < v && v < row.bottom - thin
                    // What goes beyond the row only crosses it.
                    && s.v0 >= row.top - thin && s.v1 <= row.bottom + thin
                    && !of_wall(s) && !in_text(s)
            };
            cells == compartments && !near.all.iter().any(other)
        }
    }
}
