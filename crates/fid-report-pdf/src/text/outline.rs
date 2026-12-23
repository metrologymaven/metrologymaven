//! Glyph outlines as closed polylines, for figures that are drawn and not set as text. All in
//! integers: with [`OUTLINE_UNITS`] steps to a font unit every point here is exact. Font files are hostile input: every read is bounded, composites nest at most once.
use super::sfnt::{rd16, rdi16};
use super::shape::LoadedFont;

/// Closed contours, y up, in steps of 1/[`OUTLINE_UNITS`] font unit.
pub type Outline = Vec<Vec<[i64; 2]>>;

/// Straight pieces per quadratic curve.
const STEPS: i64 = 6;
/// Two for the points halfway between two others, and the square of the steps of a curve.
pub const OUTLINE_UNITS: i64 = 2 * STEPS * STEPS;
const MAX_POINTS: usize = 4096;

impl LoadedFont {
    /// The outline of a glyph; empty for a blank one, `None` for a malformed or unknown glyph.
    pub fn outline(&self, glyph: u16) -> Option<Outline> {
        self.contours(glyph, 0)
    }

    fn contours(&self, glyph: u16, depth: u8) -> Option<Outline> {
        let p = self.parsed();
        let from = *p.loca.get(usize::from(glyph))? as usize;
        let to = *p.loca.get(usize::from(glyph) + 1)? as usize;
        let d = p.glyf.of(self.data()).get(from..to)?;
        if d.is_empty() {
            return Some(vec![]);
        }
        let count = rdi16(d, 0)?;
        if count < 0 {
            return if depth == 0 { self.composite(d) } else { None };
        }
        let count = count as usize;
        let ends = (0..count).map(|i| rd16(d, 10 + 2 * i).map(usize::from)).collect::<Option<Vec<_>>>()?;
        let total = ends.last().map_or(0, |e| e + 1);
        if total > MAX_POINTS || ends.windows(2).any(|w| w[0] >= w[1]) {
            return None;
        }
        let mut at = 12 + 2 * count + usize::from(rd16(d, 10 + 2 * count)?);
        let mut flags = Vec::with_capacity(total);
        while flags.len() < total {
            let f = *d.get(at)?;
            at += 1;
            let mut n = 1;
            if f & 8 != 0 {
                n += usize::from(*d.get(at)?);
                at += 1;
            }
            flags.extend(std::iter::repeat_n(f, n.min(total - flags.len())));
        }
        let mut axis = |short: u8, same: u8| -> Option<Vec<i64>> {
            let mut value = 0i64;
            flags
                .iter()
                .map(|f| {
                    if f & short != 0 {
                        let v = i64::from(*d.get(at)?);
                        at += 1;
                        value += if f & same != 0 { v } else { -v };
                    } else if f & same == 0 {
                        value += i64::from(rdi16(d, at)?);
                        at += 2;
                    }
                    Some(2 * value)
                })
                .collect()
        };
        let xs = axis(2, 16)?;
        let ys = axis(4, 32)?;
        let mut first = 0;
        let mut out = vec![];
        for end in ends {
            let points: Vec<_> = (first..=end).map(|i| ([xs[i], ys[i]], flags[i] & 1 != 0)).collect();
            first = end + 1;
            out.push(flatten(&points));
        }
        Some(out)
    }

    /// Parts placed by an offset, without scaling: all that the bundled fonts use.
    fn composite(&self, d: &[u8]) -> Option<Outline> {
        let mut at = 10;
        let mut out = vec![];
        for _ in 0..16 {
            let (flags, glyph) = (rd16(d, at)?, rd16(d, at + 2)?);
            at += 4;
            if flags & 2 == 0 || flags & 0xC8 != 0 {
                return None;
            }
            let (dx, dy) = if flags & 1 != 0 {
                at += 4;
                (rdi16(d, at - 4)?, rdi16(d, at - 2)?)
            } else {
                at += 2;
                (i16::from(*d.get(at - 2)? as i8), i16::from(*d.get(at - 1)? as i8))
            };
            for mut c in self.contours(glyph, 1)? {
                for p in &mut c {
                    p[0] += i64::from(dx) * OUTLINE_UNITS;
                    p[1] += i64::from(dy) * OUTLINE_UNITS;
                }
                out.push(c);
            }
            if flags & 0x20 == 0 {
                return Some(out);
            }
        }
        None
    }
}

/// Halfway between two points of even coordinates.
fn mid(a: [i64; 2], b: [i64; 2]) -> [i64; 2] {
    [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2]
}

/// On-curve points stay; two off-curve points in a row have an on-curve point between them.
/// Takes points in half font units.
fn flatten(points: &[([i64; 2], bool)]) -> Vec<[i64; 2]> {
    let n = points.len();
    let Some(&(head, on)) = points.first() else { return vec![] };
    let start = match points.last() {
        _ if on => head,
        Some(&(tail, true)) => tail,
        Some(&(tail, false)) => mid(head, tail),
        None => return vec![],
    };
    let whole = |p: [i64; 2]| p.map(|v| v * STEPS * STEPS);
    let mut out = vec![whole(start)];
    let mut pen = start;
    for i in usize::from(on)..n {
        let (p, on) = points[i];
        if on {
            out.push(whole(p));
            pen = p;
            continue;
        }
        let to = match points.get(i + 1) {
            Some(&(q, true)) => q,
            Some(&(q, false)) => mid(p, q),
            None => start,
        };
        for k in 1..=STEPS {
            let u = STEPS - k;
            out.push(std::array::from_fn(|a| u * u * pen[a] + 2 * u * k * p[a] + k * k * to[a]));
        }
        pen = to;
    }
    out.dedup();
    if out.len() > 1 && out.first() == out.last() {
        out.pop();
    }
    out
}
