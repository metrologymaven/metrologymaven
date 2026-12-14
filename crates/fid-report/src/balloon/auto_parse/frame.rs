//! Feature control frames as they are drawn: the compartments between the lines, compared with what was
//! read. A letter or a modifier that the file draws as lines is in no text, so the text alone may look
//! complete: `⌖ Ø0.5 A C` with an empty compartment, or `Ø0.5` without its drawn `Ⓜ`.

use super::layout::{Area, Line};
use super::token::{tokens, Gap, Tok};
use crate::balloon::auto_text::{SheetRect, SheetSegment};
use std::collections::BTreeMap;

/// The lines of a sheet.
#[derive(Debug, Clone, Copy)]
pub struct Drawn<'a> {
    pub segments: &'a [SheetSegment],
    /// Whether these are all. If not, no frame is certain.
    pub complete: bool,
}

impl Drawn<'_> {
    /// A sheet without lines, or one whose lines are not known, such as a scan.
    pub const NONE: Drawn<'static> = Drawn { segments: &[], complete: true };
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

/// For each frame the lines in and around it, as seen from its text. `None` if they are not all known.
pub fn strokes(frames: &[&Line<'_>], drawn: Drawn<'_>) -> Vec<Option<Vec<Area>>> {
    let unknown = || frames.iter().map(|_| None).collect();
    if !drawn.complete {
        return unknown();
    }
    let reach = |f: &&Line<'_>| {
        // Far along the text, because a frame can be long, and little above and below it.
        let (b, along, across) = (f.bbox(), LONGEST * f.height, 3 * f.height);
        let (x, y) = if f.area.turn % 2 == 1 { (across, along) } else { (along, across) };
        SheetRect {
            x0: b.x0.saturating_sub(x),
            y0: b.y0.saturating_sub(y),
            x1: b.x1.saturating_add(x),
            y1: b.y1.saturating_add(y),
        }
    };
    let reaches: Vec<SheetRect> = frames.iter().map(reach).collect();
    let band = |y: i64| y.div_euclid(BAND);
    let mut bands: BTreeMap<i64, Vec<usize>> = BTreeMap::new();
    for (i, r) in reaches.iter().enumerate() {
        // Letters are at most 50 mm high. A text that is longer than any sheet is in no frame.
        for b in band(r.y0)..=band(r.y1).min(band(r.y0).saturating_add(1_000)) {
            bands.entry(b).or_default().push(i);
        }
    }
    let mut out: Vec<Option<Vec<Area>>> = frames.iter().map(|_| Some(Vec::new())).collect();
    let (mut work, mut kept) = (0_usize, 0_usize);
    for s in drawn.segments {
        let r = SheetRect { x0: s.x0.min(s.x1), y0: s.y0.min(s.y1), x1: s.x0.max(s.x1), y1: s.y0.max(s.y1) };
        for (b, here) in bands.range(band(r.y0)..=band(r.y1)) {
            work += here.len();
            if work > MAX_WORK || kept > MAX_KEPT {
                return unknown();
            }
            for i in here {
                let (Some(q), Some(f), Some(found)) = (reaches.get(*i), frames.get(*i), out.get_mut(*i)) else {
                    continue;
                };
                // A line through several bands counts in the first one that it shares with the frame.
                let first = *b == band(r.y0).max(band(q.y0));
                let meet = r.x0 <= q.x1 && r.x1 >= q.x0 && r.y0 <= q.y1 && r.y1 >= q.y0;
                if first && meet {
                    match found {
                        Some(v) if v.len() < MAX_STROKES => {
                            v.push(Area::new(r, f.area.turn));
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
}

/// The row of compartments that a text stands in.
struct Row {
    top: i64,
    bottom: i64,
    /// Where it begins and ends.
    u: (i64, i64),
    /// The lines that bound the compartments, from the first to the last, each with its width.
    walls: Vec<(i64, i64)>,
}

/// What is drawn around the texts of a line.
enum Around {
    Nothing,
    /// Lines above and below, but no compartments between them.
    Unclear,
    Row(Row),
}

fn around(texts: &[Area], strokes: &[Area], h: i64) -> Around {
    let thin = (h / 10).max(2);
    let level: Vec<&Area> = strokes.iter().filter(|s| s.v1 - s.v0 <= thin && s.u1 - s.u0 > h).collect();
    // The next lines above and below the middle of each text. A row ends at the first of them, also if it
    // shares an outer box with the row above or below it.
    let next = |t: &Area, above: bool| {
        let (u, v) = ((t.u0 + t.u1) / 2, t.middle());
        let over = level.iter().filter(|s| s.u0 <= u && s.u1 >= u).map(|s| s.middle());
        let away = over.map(|s| if above { v - s } else { s - v }).filter(|d| *d * 3 > h && *d * 2 <= 5 * h).min();
        away.map(|d| if above { v - d } else { v + d })
    };
    let top = texts.iter().filter_map(|t| next(t, true)).max();
    let bottom = texts.iter().filter_map(|t| next(t, false)).min();
    let (Some(top), Some(bottom)) = (top, bottom) else { return Around::Nothing };

    let upright = |s: &&Area| s.u1 - s.u0 <= thin && s.v0 < bottom && s.v1 > top;
    let mut upright: Vec<&Area> = strokes.iter().filter(upright).collect();
    upright.sort_by_key(|s| (s.u0, s.u1, s.v0, s.v1));
    // Lines close to each other are the two sides of a thick one, or of two boxes side by side.
    let mut close: Vec<Vec<&Area>> = Vec::new();
    for s in upright {
        match close.last_mut() {
            Some(c) if c.last().is_some_and(|l| (s.u0 - l.u1) * 10 <= 3 * h) => c.push(s),
            _ => close.push(vec![s]),
        }
    }
    let wall = |c: &Vec<&Area>| {
        let whole = Parts::new(c.iter().map(|s| (s.v0, s.v1))).cover(top, bottom);
        let ends = (c.iter().map(|s| s.u0).min()?, c.iter().map(|s| s.u1).max()?);
        whole.then_some(ends)
    };
    let walls: Vec<(i64, i64)> = close.iter().filter_map(wall).collect();

    // Compartments side by side, each with a line above and below it.
    let edges = [top, bottom].map(|v| {
        let edge = level.iter().filter(|s| (s.middle() - v).abs() <= 2 * thin);
        Parts::new(edge.map(|s| (s.u0, s.u1)))
    });
    let mut rows: Vec<Vec<(i64, i64)>> = Vec::new();
    for pair in walls.windows(2) {
        let [a, b] = pair else { continue };
        if !edges.iter().all(|e| e.cover(a.1, b.0)) {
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
        (inside > 0).then_some((inside, Row { top, bottom, u, walls }))
    });
    rows.max_by_key(|(inside, _)| *inside).map_or(Around::Unclear, |(_, r)| Around::Row(r))
}

/// The compartments of the row that a text stands in, and the row as a whole, as boxes. A frame can be drawn
/// with single lines, and then no path of the file is a box.
pub fn boxes(line: &Line<'_>, strokes: &[Area]) -> Vec<Area> {
    let texts: Vec<Area> = line.runs.iter().map(|r| Area::new(r.bbox, line.area.turn)).collect();
    let Around::Row(row) = around(&texts, strokes, line.height) else { return Vec::new() };
    let area = |u0: i64, u1: i64| Area { turn: line.area.turn, u0, u1, v0: row.top, v1: row.bottom };
    let mut out: Vec<Area> = row.walls.windows(2).filter_map(|w| Some(area(w.first()?.1, w.last()?.0))).collect();
    out.push(area(row.u.0, row.u.1));
    out
}

/// Whether the frames of a line were read as they are drawn: `compartments` of them, with nothing else in
/// them. Without any lines there is nothing to compare.
pub fn as_drawn(line: &Line<'_>, compartments: usize, strokes: &[Area]) -> bool {
    let (a, h) = (&line.area, line.height);
    let thin = (h / 10).max(2);
    let texts: Vec<Area> = line.runs.iter().map(|r| Area::new(r.bbox, a.turn)).collect();
    let centre = |s: &Area| ((s.u0 + s.u1) / 2, s.middle());
    let in_text = |s: &Area| {
        let (u, v) = centre(s);
        texts.iter().any(|t| t.u0 - thin <= u && u <= t.u1 + thin && t.v0 - thin <= v && v <= t.v1 + thin)
    };
    match around(&texts, strokes, h) {
        Around::Unclear => false,
        Around::Nothing => !strokes.iter().any(|s| {
            let (u, v) = centre(s);
            a.u0 < u && u < a.u1 && a.v0 + thin < v && v < a.v1 - thin && !in_text(s)
        }),
        Around::Row(row) => {
            // In a box without lines in it, characters must separate the compartments.
            let bars = line.runs.iter().flat_map(|r| tokens([(Gap::Space, r.text.untrusted_value().as_str())]));
            let cells = match row.walls.len() - 1 {
                1 => bars.filter(|t| t.tok == Tok::Bar).count() + 1,
                n => n,
            };
            let of_wall = |s: &Area| row.walls.iter().any(|w| w.0 <= s.u0 && s.u1 <= w.1);
            let other = |s: &&Area| {
                let (u, v) = centre(s);
                row.u.0 < u && u < row.u.1 && row.top + thin < v && v < row.bottom - thin
                    // What goes beyond the row only crosses it.
                    && s.v0 >= row.top - thin && s.v1 <= row.bottom + thin
                    && !of_wall(s) && !in_text(s)
            };
            cells == compartments && !strokes.iter().any(|s| other(&s))
        }
    }
}
