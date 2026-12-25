//! Places for balloons: near the callout, on no text, on no other balloon and on no leader line.
//!
//! The sheet is divided into small squares. A table of sums says in one step whether a rectangle
//! has text in it, so that the cost does not grow with the amount of text.

use crate::balloon::auto_text::SheetRect;
use crate::balloon::sheet::SheetPoint;

/// Radius of a balloon, 4 mm: room for three digits of 8 pt with a quarter of their height around them.
pub const BALLOON_RADIUS_CMM: i64 = 400;
/// Free space around a balloon, 1 mm.
pub const CLEARANCE_CMM: i64 = 100;
/// Size of a square, 1 mm, or more on a sheet that would have more than [`MAX_CELLS`] on a side.
const CELL_CMM: i64 = 100;
const MAX_CELLS: i64 = 1500;
/// How much farther each ring of places is, and how many there are.
const RING_CMM: i64 = 400;
const RINGS: i64 = 12;
/// Directions from the callout, in the order in which they are tried.
const DIRECTIONS: [(i64, i64); 8] = [(1, -1), (-1, -1), (1, 1), (-1, 1), (0, -1), (0, 1), (1, 0), (-1, 0)];

const LABEL: u8 = 1;
const LEADER: u8 = 2;

/// A balloon's place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub anchor: SheetPoint,
    pub label: SheetPoint,
    /// False if every place that was tried is taken; the first one is given then.
    pub free: bool,
}

/// The squares of one sheet.
pub struct Board {
    width: i64,
    height: i64,
    cell: i64,
    cols: usize,
    /// Number of squares with text above and left of each corner.
    sums: Vec<u32>,
    taken: Vec<u8>,
}

fn at(i: i64) -> usize {
    usize::try_from(i).unwrap_or(0)
}

impl Board {
    /// A sheet of this size with these texts on it.
    pub fn new((width, height): (i64, i64), texts: &[SheetRect]) -> Board {
        let (width, height) = (width.max(1), height.max(1));
        let cell = CELL_CMM.max(width.max(height) / MAX_CELLS + 1);
        let (cols, rows) = (at(width / cell) + 1, at(height / cell) + 1);
        let mut board =
            Board { width, height, cell, cols, sums: vec![0; (cols + 1) * (rows + 1)], taken: vec![0; cols * rows] };
        // The corners of each text first; their running sum is the number of texts on each square.
        let mut edges = vec![0_i32; (cols + 1) * (rows + 1)];
        for t in texts {
            let Some((c0, r0, c1, r1)) = board.squares(*t) else { continue };
            for (r, c, n) in [(r0, c0, 1), (r0, c1 + 1, -1), (r1 + 1, c0, -1), (r1 + 1, c1 + 1, 1)] {
                if let Some(e) = edges.get_mut(r * (cols + 1) + c) {
                    *e = e.saturating_add(n);
                }
            }
        }
        let mut above = vec![0_i32; cols + 1];
        for r in 0..rows {
            let (mut texts_here, mut sum) = (0_i32, 0_u32);
            for c in 0..cols {
                let edge = edges.get(r * (cols + 1) + c).copied().unwrap_or(0);
                if let Some(a) = above.get_mut(c) {
                    *a = a.saturating_add(edge);
                    texts_here = texts_here.saturating_add(*a);
                }
                sum += u32::from(texts_here > 0);
                let up = board.sums.get(r * (cols + 1) + c + 1).copied().unwrap_or(0);
                if let Some(s) = board.sums.get_mut((r + 1) * (cols + 1) + c + 1) {
                    *s = up + sum;
                }
            }
        }
        board
    }

    /// The squares that a rectangle touches, or `None` if it is off the sheet.
    fn squares(&self, r: SheetRect) -> Option<(usize, usize, usize, usize)> {
        if r.x1 < 0 || r.y1 < 0 || r.x0 > self.width || r.y0 > self.height {
            return None;
        }
        let x = |v: i64| at(v.clamp(0, self.width) / self.cell);
        let y = |v: i64| at(v.clamp(0, self.height) / self.cell);
        Some((x(r.x0), y(r.y0), x(r.x1), y(r.y1)))
    }

    fn has_text(&self, r: SheetRect) -> bool {
        let Some((c0, r0, c1, r1)) = self.squares(r) else { return false };
        let sum = |r: usize, c: usize| self.sums.get(r * (self.cols + 1) + c).copied().unwrap_or(0);
        sum(r1 + 1, c1 + 1) + sum(r0, c0) > sum(r0, c1 + 1) + sum(r1 + 1, c0)
    }

    fn has_mark(&self, r: SheetRect, marks: u8) -> bool {
        let Some((c0, r0, c1, r1)) = self.squares(r) else { return false };
        (r0..=r1).any(|r| {
            let row = self.taken.get(r * self.cols + c0..=r * self.cols + c1).unwrap_or(&[]);
            row.iter().any(|t| t & marks != 0)
        })
    }

    fn mark(&mut self, r: SheetRect, mark: u8) {
        let Some((c0, r0, c1, r1)) = self.squares(r) else { return };
        for r in r0..=r1 {
            let row = self.taken.get_mut(r * self.cols + c0..=r * self.cols + c1).unwrap_or(&mut []);
            row.iter_mut().for_each(|t| *t |= mark);
        }
    }

    /// Points on the line from `a` to `b`, less than a square apart.
    fn line(&self, a: SheetPoint, b: SheetPoint) -> impl Iterator<Item = SheetRect> {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let n = dx.abs().max(dy.abs()) / self.cell + 1;
        (0..=n).map(move |i| {
            let (x, y) = (a.x + dx * i / n, a.y + dy * i / n);
            SheetRect::new(x, y, x, y)
        })
    }

    /// Records a balloon.
    pub fn add(&mut self, anchor: SheetPoint, label: SheetPoint) {
        self.mark(around(label, BALLOON_RADIUS_CMM), LABEL);
        let points: Vec<SheetRect> = self.line(anchor, label).collect();
        points.into_iter().for_each(|p| self.mark(p, LEADER));
    }

    /// Finds a place for the balloon of `callout` and records it.
    pub fn place(&mut self, callout: SheetRect) -> Place {
        let (a, b) = (SheetPoint::new(callout.x0, callout.y0), SheetPoint::new(callout.x1, callout.y1));
        let (a, b) = (self.inside(a), self.inside(b));
        let callout = SheetRect::new(a.x, a.y, b.x, b.y);
        let first = self.candidate(callout, 0, DIRECTIONS[0]);
        let found = (0..RINGS)
            .flat_map(|ring| DIRECTIONS.iter().map(move |d| (ring, *d)))
            .map(|(ring, d)| self.candidate(callout, ring, d))
            .find(|(anchor, label)| self.is_free(*anchor, *label));
        let (anchor, label) = found.unwrap_or((first.0, self.inside(first.1)));
        self.add(anchor, label);
        Place { anchor, label, free: found.is_some() }
    }

    fn candidate(&self, c: SheetRect, ring: i64, (dx, dy): (i64, i64)) -> (SheetPoint, SheetPoint) {
        let d = BALLOON_RADIUS_CMM + CLEARANCE_CMM + self.cell + ring * RING_CMM;
        // A step in both directions is shorter in each.
        let d = if dx != 0 && dy != 0 { d * 7 / 10 + self.cell } else { d };
        let along = |from: i64, to: i64, s: i64| match s {
            0 => from + (to - from) / 2,
            1 => to + d,
            _ => from - d,
        };
        let label = SheetPoint::new(along(c.x0, c.x1, dx), along(c.y0, c.y1, dy));
        let nearest = SheetPoint::new(label.x.clamp(c.x0, c.x1), label.y.clamp(c.y0, c.y1));
        (nearest, label)
    }

    fn inside(&self, p: SheetPoint) -> SheetPoint {
        SheetPoint::new(p.x.clamp(0, self.width), p.y.clamp(0, self.height))
    }

    fn is_free(&self, anchor: SheetPoint, label: SheetPoint) -> bool {
        let r = around(label, BALLOON_RADIUS_CMM + CLEARANCE_CMM);
        let on_sheet = r.x0 >= 0 && r.y0 >= 0 && r.x1 <= self.width && r.y1 <= self.height;
        on_sheet
            && !self.has_text(r)
            && !self.has_mark(r, LABEL | LEADER)
            && !self.line(anchor, label).any(|p| self.has_mark(p, LABEL))
    }
}

/// The square that a circle touches from within.
fn around(p: SheetPoint, radius: i64) -> SheetRect {
    SheetRect::new(p.x - radius, p.y - radius, p.x + radius, p.y + radius)
}
