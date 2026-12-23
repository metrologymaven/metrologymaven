//! Faces: flatness, orientation to one plane, and the distance of two of them.
//!
//! A face is the plane of least squares through its points, and above that a surface of the second
//! degree: how it leans, bends and twists. That surface is followed to the edges of the stated size.
//! What the points are off it is added on top. The weights of the points at the edges say how much an
//! error of a point grows on the way.
//!
//! The greatest value of such a surface over a rectangle is at a corner, at the vertex of an edge or at
//! its own vertex, and is taken there and not on a grid. On the edge of a circle it is looked for in
//! steps, and what lies between two steps of the angle s can be higher by no more than `K s^2 / 8`,
//! where K is the greatest second derivative along the circle; that is added ([`highest`]).
//!
//! The middle of the points need not be that of the face. How much two places of the face differ along
//! a direction changes linearly with where the face is, because what is of the second degree cancels,
//! so the corners of the area that it can be in are enough.
//!
//! Which way a rectangle lies is not stated either. The points show it well when they go into the
//! corners, but eight points at the corners of an octagon fit into a square both ways, and its corners
//! are then somewhere else. So every direction in which the points fit into the size counts, in steps
//! of an angle with the size made larger by what lies between two steps ([`frames`]).

use super::{
    across, between_points, cross, dot, inverse, least_error, mm, principal, root, sub, unit, Extent, Gap, Lin, Proof,
    Rough, Shape, MAX_EMPTY, MAX_GAIN, V3,
};
use crate::evidence::{enough, Spread};
use fid_num::f::{atan2, cos, sin};
use std::f64::consts::{PI, TAU};

/// The least points of a face.
const LEAST: usize = 9;
/// The part of the size that the points may leave out, and the length in metres that they may leave
/// out in any case, both edges together.
const LEFT_OUT: f64 = 0.1;
const MARGIN: f64 = 4e-3;
/// The least part of a rectangle that lies between its points when none of it is stated as empty.
const FILLED: f64 = 0.7;
/// Steps around a circle, whose misses are added.
const STEPS: usize = 128;
/// Steps across a face for the growth of an error, whose misses are added.
const FIELDS: usize = 12;
/// The step of the direction of a rectangle as a part of its width over its length, and the most steps.
const TURN: f64 = 0.01;
const MOST_TURNS: f64 = 20_000.0;
/// The widest angle without points at the edge of a round face, a little under half a turn.
const OPEN: f64 = 2.8;

/// The points of a face and its size as somebody stated it.
#[derive(Debug, Clone, Copy)]
pub struct Face<'a> {
    /// What to call it: `the face`, `datum A`.
    pub name: &'a str,
    /// Its measured points in metres.
    pub points: &'a [V3],
    /// Its size.
    pub extent: Option<Extent>,
}

/// The surface through the points of a face.
struct Surface {
    /// The middle of the points, and the directions along, across and out of the face.
    o: V3,
    axes: [V3; 3],
    /// Half of what the points reach along and across.
    half: [f64; 2],
    /// Each point along, across and above the plane.
    local: Vec<V3>,
    model: Option<Model>,
    missing: Vec<Gap>,
    /// Nothing is missing, so the surface holds for the whole face.
    known: bool,
    judged_on: Option<String>,
    beyond: f64,
    rough: Option<Rough>,
}

/// One way in which the face can lie about its points.
struct Frame {
    /// The direction of the length along and across.
    turn: [f64; 2],
    /// The middle of the points, seen that way.
    mid: [f64; 2],
    /// Half the size.
    size: [f64; 2],
    /// The corners of an area that its middle is in, along and across from that of the points.
    mids: Vec<[f64; 2]>,
}

impl Frame {
    /// The surface `c` over places from -1 to 1 along and across this frame; `size` is what its places
    /// are parts of.
    fn seen(&self, c: [f64; 6], size: [f64; 2]) -> [f64; 6] {
        let [x, y] = [0, 1].map(|k| self.mid[k] / size[k]);
        let (a, b) = (self.turn[0] * self.size[0] / size[0], -self.turn[1] * self.size[1] / size[0]);
        let (d, e) = (self.turn[1] * self.size[0] / size[1], self.turn[0] * self.size[1] / size[1]);
        let gx = c[1] + 2.0 * c[3] * x + c[4] * y;
        let gy = c[2] + 2.0 * c[5] * y + c[4] * x;
        [
            six(c, phi(x, y)),
            gx * a + gy * d,
            gx * b + gy * e,
            c[3] * a * a + c[4] * a * d + c[5] * d * d,
            2.0 * c[3] * a * b + c[4] * (a * e + b * d) + 2.0 * c[5] * d * e,
            c[3] * b * b + c[4] * b * e + c[5] * e * e,
        ]
    }

    /// Where the middle can be, as parts of the size.
    fn middles(&self) -> impl Iterator<Item = [f64; 2]> + '_ {
        self.mids.iter().map(|m| [0, 1].map(|k| m[k] / self.size[k]))
    }

    /// How far over the size the face can reach from the middle of the points, along and across.
    fn far(&self, round: bool) -> [f64; 2] {
        if round {
            [1.0 + self.middles().map(|m| root(m[0] * m[0] + m[1] * m[1])).fold(0.0, f64::max); 2]
        } else {
            [0, 1].map(|k| 1.0 + self.middles().map(|m| m[k].abs()).fold(0.0, f64::max))
        }
    }

    /// The directions along and across in space.
    fn axes(&self, of: &Surface) -> [V3; 2] {
        let [c, s] = self.turn;
        let way = |x: f64, y: f64| [0, 1, 2].map(|k| x * of.axes[0][k] + y * of.axes[1][k]);
        [way(c, s), way(-s, c)]
    }
}

/// Every way in which a rectangle of twice `size` can lie about points with these corners. Each of them
/// is inside one of the frames about the same middle.
fn frames(corners: &[[f64; 2]], size: [f64; 2]) -> Vec<Frame> {
    let steps = (PI * size[0] / (TURN * size[1])).ceil().clamp(1.0, MOST_TURNS);
    let step = PI / steps;
    let (c, s) = (cos(step / 2.0).unwrap_or(1.0), sin(step / 2.0).unwrap_or(1.0));
    let larger = [size[0] * c + size[1] * s, size[1] * c + size[0] * s];
    let one = |i: usize| {
        let a = step * i as f64;
        let turn = [cos(a).ok()?, sin(a).ok()?];
        let (l0, h0) = range(corners.iter().map(|p| p[0] * turn[0] + p[1] * turn[1]));
        let (l1, h1) = range(corners.iter().map(|p| p[1] * turn[0] - p[0] * turn[1]));
        let half = [(h0 - l0) / 2.0, (h1 - l1) / 2.0];
        let past = [0, 1].map(|k| larger[k] - half[k]);
        // The first is the smallest rectangle around the points, and is always one.
        if i > 0 && past.iter().any(|p| *p < 0.0) {
            return None;
        }
        let mid = [(l0 + h0) / 2.0, (l1 + h1) / 2.0];
        let mid = [mid[0] * turn[0] - mid[1] * turn[1], mid[0] * turn[1] + mid[1] * turn[0]];
        let [x, y] = past.map(|p| p.max(0.0));
        Some(Frame { turn, mid, size: larger, mids: vec![[x, y], [x, -y], [-x, y], [-x, -y]] })
    };
    (0..steps as usize).filter_map(one).collect()
}

/// The corners of an area that the middle of a round face with this radius is in, when these places are
/// on it. From each of them it is no further than the radius, so on the line through the middle of the
/// places it is no further the other way than what the place lacks to the radius. `None` when that
/// leaves one side open. `out` are the places that are the furthest out, each in its direction.
fn middles(out: &[[f64; 2]], radius: f64) -> Option<Vec<[f64; 2]>> {
    // `n . c <= by` for each of them.
    let sides: Vec<([f64; 2], f64)> = out
        .iter()
        .map(|p| (p, root(p[0] * p[0] + p[1] * p[1])))
        .filter(|(_, r)| *r > 0.0)
        .map(|(p, r)| (p.map(|x| -x / r), (radius - r).max(0.0)))
        .collect();
    let mut angles: Vec<f64> = sides.iter().filter_map(|(n, _)| atan2(n[1], n[0]).ok()).collect();
    angles.sort_by(f64::total_cmp);
    let first = *angles.first()?;
    let next = angles.iter().skip(1).copied().chain([first + TAU]);
    if angles.iter().zip(next).any(|(a, b)| b - a > OPEN) {
        return None;
    }
    let mut corners = Vec::new();
    for (i, (a, x)) in sides.iter().enumerate() {
        for (b, y) in sides.iter().skip(i + 1) {
            let det = a[0] * b[1] - a[1] * b[0];
            if det.abs() < 1e-9 {
                continue;
            }
            let c = [(x * b[1] - y * a[1]) / det, (y * a[0] - x * b[0]) / det];
            if sides.iter().all(|(n, by)| n[0] * c[0] + n[1] * c[1] <= by + 1e-9 * radius) {
                corners.push(c);
            }
        }
    }
    (!corners.is_empty()).then_some(corners)
}

/// The second degree, and where it is looked at.
struct Model {
    coef: [f64; 6],
    frames: Vec<Frame>,
    /// Half the size, at least that of the points.
    size: [f64; 2],
    round: bool,
    /// A rectangle with all of its corners.
    whole: bool,
    /// The least and the greatest that a point is off the surface.
    off: (f64, f64),
    /// By what the error of a point grows at the worst edge.
    gain: f64,
}

fn phi(x: f64, y: f64) -> [f64; 6] {
    [1.0, x, y, x * x, x * y, y * y]
}

/// In which of eight directions from the middle a point is; the first is along the face.
fn eighth(p: &V3) -> usize {
    let a = atan2(p[1], p[0]).unwrap_or(0.0);
    (((a + TAU + PI / 8.0) / (PI / 4.0)).floor() as usize) % 8
}

/// The greatest value of the surface `c`, as [`phi`] has it, over a rectangle about `mid` with these
/// halves, or over a circle with the first of them as its radius. Never less than it is.
fn highest(c: [f64; 6], mid: [f64; 2], half: [f64; 2], round: bool) -> f64 {
    let f = |u: f64, v: f64| six(c, phi(mid[0] + u, mid[1] + v));
    // About the middle.
    let (a, b) = (c[1] + 2.0 * c[3] * mid[0] + c[4] * mid[1], c[2] + 2.0 * c[5] * mid[1] + c[4] * mid[0]);
    let det = 4.0 * c[3] * c[5] - c[4] * c[4];
    let own = [(c[4] * b - 2.0 * c[5] * a) / det, (c[4] * a - 2.0 * c[3] * b) / det];
    let within = if round {
        root(own[0] * own[0] + own[1] * own[1]) <= half[0]
    } else {
        own[0].abs() <= half[0] && own[1].abs() <= half[1]
    };
    let mut best = if within { f(own[0], own[1]) } else { f64::NEG_INFINITY };
    if round {
        let r = half[0];
        let step = TAU / STEPS as f64;
        for i in 0..STEPS {
            let t = step * i as f64;
            best = best.max(f(r * cos(t).unwrap_or(1.0), r * sin(t).unwrap_or(0.0)));
        }
        let bend = (c[3] - c[5]) / 2.0;
        let twist = c[4] / 2.0;
        let second = r * root(a * a + b * b) + 4.0 * r * r * root(bend * bend + twist * twist);
        return best + second * step * step / 8.0;
    }
    for s in [-1.0, 1.0] {
        let (u, v) = (s * half[0], s * half[1]);
        // The vertex of each edge, and its ends.
        let (y, x) = (-(b + c[4] * u) / (2.0 * c[5]), -(a + c[4] * v) / (2.0 * c[3]));
        for y in [y, half[1], -half[1]].into_iter().filter(|y| y.abs() <= half[1]) {
            best = best.max(f(u, y));
        }
        if x.abs() <= half[0] {
            best = best.max(f(x, v));
        }
    }
    best
}

/// The most that the error of a point can grow by over a rectangle with these halves, or over a circle
/// with the first of them. Each of `weights` is a surface as [`phi`] has it, by which a point counts.
fn growth(weights: &[[f64; 6]], half: [f64; 2], round: bool) -> f64 {
    // Between places whose sums of the absolute weights are known, a weight is no further from zero than
    // straight lines between them say, and what it bends beyond these.
    let (places, beyond): (Vec<[f64; 2]>, f64) = if round {
        let (rings, turn) = (FIELDS / 2, 4 * FIELDS);
        let (s, t) = (half[0] / rings as f64, TAU / turn as f64);
        let places = (0..=rings).flat_map(|i| (0..turn).map(move |j| (s * i as f64, t * j as f64)));
        let bend = |w: &[f64; 6]| {
            let (bend, twist) = ((w[3] - w[5]) / 2.0, w[4] / 2.0);
            let around = root(bend * bend + twist * twist);
            let along = 2.0 * ((w[3] + w[5]).abs() / 2.0 + around);
            let turned = half[0] * root(w[1] * w[1] + w[2] * w[2]) + 4.0 * half[0] * half[0] * around;
            (along * s * s + turned * t * t) / 8.0
        };
        let on = |(r, a): (f64, f64)| [r * cos(a).unwrap_or(1.0), r * sin(a).unwrap_or(0.0)];
        (places.map(on).collect(), weights.iter().map(bend).sum())
    } else {
        let s = half.map(|h| 2.0 * h / FIELDS as f64);
        let at = move |i: usize, k: usize| s[k] * i as f64 - half[k];
        let places = (0..=FIELDS).flat_map(|i| (0..=FIELDS).map(move |j| [at(i, 0), at(j, 1)])).collect();
        let bend = |w: &[f64; 6]| (w[3].abs() * s[0] * s[0] + w[5].abs() * s[1] * s[1]) / 4.0;
        (places, weights.iter().map(bend).sum())
    };
    let sum = |[x, y]: [f64; 2]| {
        let f = phi(x, y);
        weights.iter().map(|w| six(*w, f).abs()).sum::<f64>()
    };
    places.into_iter().map(sum).fold(0.0, f64::max) + beyond
}

fn six(a: [f64; 6], b: [f64; 6]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn range(values: impl IntoIterator<Item = f64>) -> (f64, f64) {
    values.into_iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), x| (l.min(x), h.max(x)))
}

/// The corners of the smallest polygon around the points, against the clock.
fn hull(mut p: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    p.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    let turn = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    let mut out: Vec<[f64; 2]> = Vec::with_capacity(p.len() + 1);
    for back in [false, true] {
        let from = out.len();
        let order: Box<dyn Iterator<Item = &[f64; 2]>> =
            if back { Box::new(p.iter().rev()) } else { Box::new(p.iter()) };
        for q in order {
            while let [.., a, b] = out.get(from..).unwrap_or_default() {
                if turn(*a, *b, *q) > 0.0 {
                    break;
                }
                out.pop();
            }
            out.push(*q);
        }
        out.pop();
    }
    out
}

fn place(p: V3) -> String {
    format!("x {:.1}, y {:.1}, z {:.1}", p[0] * 1e3 + 0.0, p[1] * 1e3 + 0.0, p[2] * 1e3 + 0.0)
}

impl Surface {
    /// `None` when the points do not even make a plane.
    fn of(face: &Face<'_>) -> Option<Surface> {
        enough(face.points, 3, Spread::Plane).ok()?;
        let (o, [_, _, n]) = principal(face.points)?;
        let (u, v) = across(n)?;
        let flat: Vec<[f64; 2]> = face.points.iter().map(|p| sub(*p, o)).map(|q| [dot(q, u), dot(q, v)]).collect();
        // The smallest rectangle around the points has a side along a side of the polygon.
        let corners = hull(flat);
        // Its area, the direction of that side, the middle and the halves of the sides.
        let mut best: Option<(f64, V3, [f64; 2], [f64; 2])> = None;
        let mut area = 0.0;
        for (i, a) in corners.iter().enumerate() {
            let b = corners.get((i + 1) % corners.len())?;
            area += (a[0] * b[1] - a[1] * b[0]) / 2.0;
            let Some(d) = unit([b[0] - a[0], b[1] - a[1], 0.0]) else { continue };
            let (x0, x1) = range(corners.iter().map(|c| c[0] * d[0] + c[1] * d[1]));
            let (y0, y1) = range(corners.iter().map(|c| c[1] * d[0] - c[0] * d[1]));
            let (along, square) = ((x1 - x0) / 2.0, (y1 - y0) / 2.0);
            if best.as_ref().is_none_or(|b| along * square < b.0) {
                best = Some((along * square, d, [(x0 + x1) / 2.0, (y0 + y1) / 2.0], [along, square]));
            }
        }
        let (_, d, mid, mut half) = best?;
        let mut e = [0, 1, 2].map(|k| d[0] * u[k] + d[1] * v[k]);
        let mut f = [0, 1, 2].map(|k| d[0] * v[k] - d[1] * u[k]);
        let o = [0, 1, 2].map(|k| o[k] + mid[0] * e[k] + mid[1] * f[k]);
        if half[0] < half[1] {
            (e, f) = (f, e.map(|x| -x));
            half = [half[1], half[0]];
        }
        let local = face.points.iter().map(|p| sub(*p, o)).map(|q| [dot(q, e), dot(q, f), dot(q, n)]).collect();
        let mut s = Surface {
            o,
            axes: [e, f, n],
            half,
            local,
            model: None,
            missing: Vec::new(),
            known: false,
            judged_on: None,
            beyond: 0.0,
            rough: None,
        };
        s.extend(face, area);
        s.known = s.missing.is_empty() && s.model.is_some();
        Some(s)
    }

    /// The point of the part at these coordinates of the face.
    fn at(&self, x: f64, y: f64) -> V3 {
        [0, 1, 2].map(|k| self.o[k] + x * self.axes[0][k] + y * self.axes[1][k])
    }

    /// Carries the surface to the stated size, or says why not.
    fn extend(&mut self, face: &Face<'_>, area: f64) {
        let name = face.name;
        let (size, round, empty) = match face.extent {
            Some(Extent::Rect { length, width, empty }) => {
                ([length.max(width) / 2.0, length.min(width) / 2.0], false, empty)
            }
            Some(Extent::Disc { diameter, empty }) => ([diameter / 2.0; 2], true, empty),
            _ => {
                let text = format!("It is not known how large {name} is, so nobody knows how much of it was measured.");
                let next = format!("State the size of {name} with surfaces: its length and width, or its diameter.");
                self.missing.push(Gap::of("extent_unknown", text, next));
                return;
            }
        };
        if !size.iter().all(|s| s.is_finite() && *s > 0.0) || empty > MAX_EMPTY {
            self.missing.push(Gap::of(
                "extent_unknown",
                format!("The size of {name} makes no sense."),
                "State the size as it is.",
            ));
            return;
        }
        let mut outmost = Vec::new();
        if round {
            // How far out the points are in each of eight directions, and the least of that.
            let mut out = [(0.0_f64, [0.0; 2]); 8];
            for p in &self.local {
                let r = root(p[0] * p[0] + p[1] * p[1]);
                if let Some(o) = out.get_mut(eighth(p)).filter(|o| r > o.0) {
                    *o = (r, [p[0], p[1]]);
                }
            }
            let (least, most) = range(out.iter().map(|o| o.0).filter(|r| *r > 0.0));
            outmost = out.map(|o| o.1).to_vec();
            self.half = [least; 2];
            self.beyond = 2.0 * (most - size[0]).max(0.0);
        } else {
            self.beyond = (0..2).map(|k| 2.0 * (self.half[k] - size[k])).fold(0.0, f64::max);
        }
        let shape = if round {
            format!("a round face of {} mm", mm(2.0 * size[0]))
        } else {
            format!("a face of {} x {} mm", mm(2.0 * size[0]), mm(2.0 * size[1]))
        };
        let holes = if empty > 0 { format!(", {empty} of its nine fields stated as empty") } else { String::new() };
        self.judged_on = Some(format!(
            "{name} was judged as {shape}{holes}, from {} points. Lean, bow and twist only: a dent, a scratch or a wave between the points is not seen.",
            self.local.len()
        ));
        if self.local.len() < LEAST {
            let text = format!("{name} has {} points, and that is too few to say how it bends.", self.local.len());
            let next = format!("Measure {name} at {LEAST} places or more, in three rows of three up to its edges.");
            self.missing.push(Gap::of("too_few_places", text, next));
            return;
        }
        let short = (0..2).find(|k| 2.0 * (size[*k] - self.half[*k]) > (LEFT_OUT * 2.0 * size[*k]).max(MARGIN));
        if let Some(k) = short {
            let side = if round { "" } else { ["along its length ", "across its width "][k] };
            let text = format!(
                "The points of {name} reach over {} of {} mm {side}only.",
                mm(2.0 * self.half[k]),
                mm(2.0 * size[k])
            );
            let e = [[self.half[0], 0.0], [0.0, self.half[1]]][k];
            let next = format!(
                "Add points nearer to the edges, beyond {} and beyond {} mm.",
                place(self.at(e[0], e[1])),
                place(self.at(-e[0], -e[1]))
            );
            self.missing.push(Gap::of("surface_not_covered", text, next));
        }
        let size = [0, 1].map(|k| size[k].max(self.half[k]));
        // The middle of each field without a point.
        let mut fields: Vec<Option<[f64; 2]>> = if round {
            let ring = (0..8).map(|i| f64::from(i) * PI / 4.0);
            let ring = ring.map(|a| [cos(a).unwrap_or(0.0), sin(a).unwrap_or(0.0)].map(|x| x * size[0] * 0.8));
            std::iter::once([0.0; 2]).chain(ring).map(Some).collect()
        } else {
            let third = |i: usize, k: usize| (i as f64 - 1.0) * self.half[k] * 2.0 / 3.0;
            (0..9).map(|i| Some([third(i % 3, 0), third(i / 3, 1)])).collect()
        };
        for p in &self.local {
            let field = if round {
                if root(p[0] * p[0] + p[1] * p[1]) < size[0] / 3.0 {
                    0
                } else {
                    1 + eighth(p)
                }
            } else {
                let third = |k: usize| (((p[k] / self.half[k] + 1.0) * 1.5).floor().max(0.0) as usize).min(2);
                third(0) + 3 * third(1)
            };
            if let Some(f) = fields.get_mut(field) {
                *f = None;
            }
        }
        let bare: Vec<String> = fields.iter().flatten().map(|f| place(self.at(f[0], f[1]))).collect();
        if bare.len() > empty {
            let text = format!("{} of the nine fields of {name} have no point.", bare.len());
            let next = format!(
                "Add points near {} mm. If there is a hole or no surface there, state the number of empty fields.",
                bare.join("; near ")
            );
            self.missing.push(Gap::of("surface_not_covered", text, next));
        }
        if !round && empty == 0 && area < FILLED * 4.0 * size[0] * size[1] {
            let text = format!("The points of {name} leave its corners out.");
            self.missing.push(Gap::of(
                "surface_not_covered",
                text,
                "Add points near the corners, or state the diameter if the face is round.",
            ));
        }
        let mut m = [[0.0; 6]; 6];
        let mut b = [0.0; 6];
        for p in &self.local {
            let f = phi(p[0] / size[0], p[1] / size[1]);
            for i in 0..6 {
                b[i] += f[i] * p[2];
                for j in 0..6 {
                    m[i][j] += f[i] * f[j];
                }
            }
        }
        let too_near = |gain: String| {
            Gap::of(
                "points_too_near",
                format!(
                    "From where the points of {name} are, an error of a point grows {gain} on the way to the edge."
                ),
                "Add points nearer to the edges and corners.",
            )
        };
        let Some(inv) = inverse(m) else {
            self.missing.push(too_near("without a bound".to_owned()));
            return;
        };
        let coef = inv.map(|row| six(row, b));
        let heights: Vec<f64> = self.local.iter().map(|p| p[2]).collect();
        let seen: Vec<[f64; 6]> = self.local.iter().map(|p| phi(p[0] / size[0], p[1] / size[1])).collect();
        let columns: Vec<Vec<f64>> = (0..6).map(|k| seen.iter().map(|f| f[k]).collect()).collect();
        // The plane that the heights are above leans a little, so places are off by a slope of a height, and the
        // surface has a slope there too.
        let (low, high) = range(heights.iter().copied());
        let bent = 4.0 * (high - low).powi(3) / (size[0].min(size[1]) * size[0].min(size[1]));
        self.rough = least_error(&heights, &columns).and_then(|(error, i)| {
            Some(Rough {
                error: error - bent,
                at: *face.points.get(i)?,
                shape: "surface that only leans, bows and twists",
            })
        });
        let off = range(self.local.iter().map(|p| p[2] - six(coef, phi(p[0] / size[0], p[1] / size[1]))));
        let frames = if round {
            let Some(mids) = middles(&outmost, size[0]) else {
                self.missing.push(Gap::of(
                    "surface_not_covered",
                    format!(
                        "The points of {name} leave one side of its edge out, so nobody knows where its middle is."
                    ),
                    "Add points all around near the edge.",
                ));
                return;
            };
            vec![Frame { turn: [1.0, 0.0], mid: [0.0; 2], size, mids }]
        } else {
            frames(&hull(self.local.iter().map(|p| [p[0], p[1]]).collect()), size)
        };
        let weights: Vec<[f64; 6]> =
            self.local.iter().map(|p| inv.map(|row| six(row, phi(p[0] / size[0], p[1] / size[1])))).collect();
        let gain = frames.iter().map(|f| {
            let weights: Vec<[f64; 6]> = weights.iter().map(|w| f.seen(*w, size)).collect();
            growth(&weights, f.far(round), round)
        });
        let gain = gain.fold(1.0, |a: f64, b| if b > a || b.is_nan() { b } else { a });
        if gain.is_nan() || gain > MAX_GAIN {
            self.missing.push(too_near(format!("{gain:.0} times")));
        }
        self.model = Some(Model { coef, frames, size, round, whole: !round && empty == 0, off, gain });
    }

    /// The surface of places along `m`, over places of which one is the end of the size, and what the
    /// points are off it at the least and at the most.
    fn seen(&self, q: &Model, m: V3) -> ([f64; 6], (f64, f64)) {
        let [x, y, z] = self.axes.map(|a| dot(a, m));
        let mut c = q.coef.map(|c| c * z);
        c[0] += dot(self.o, m);
        c[1] += x * q.size[0];
        c[2] += y * q.size[1];
        (c, if z >= 0.0 { (q.off.0 * z, q.off.1 * z) } else { (q.off.1 * z, q.off.0 * z) })
    }

    /// The least and the greatest place along `m` over the whole face, wherever it is about its points.
    fn along(&self, m: V3) -> Option<(f64, f64)> {
        let q = self.model.as_ref()?;
        let (c, off) = self.seen(q, m);
        let ends = [c.map(|x| -x), c].map(|c| {
            let one = |f: &Frame| highest(f.seen(c, q.size), [0.0; 2], f.far(q.round), q.round);
            q.frames.iter().map(one).fold(f64::NEG_INFINITY, f64::max)
        });
        Some((off.0 - ends[0], off.1 + ends[1]))
    }

    /// The most that one face needs along `m`.
    fn spread(&self, m: V3) -> Option<f64> {
        let q = self.model.as_ref()?;
        let (c, off) = self.seen(q, m);
        let wide = |f: &Frame| {
            let c = f.seen(c, q.size);
            let wide = |mid| highest(c, mid, [1.0; 2], q.round) + highest(c.map(|x| -x), mid, [1.0; 2], q.round);
            f.middles().map(wide).fold(0.0, f64::max)
        };
        Some(q.frames.iter().map(wide).fold(0.0, f64::max) + (off.1 - off.0))
    }

    fn gain(&self) -> f64 {
        self.model.as_ref().map_or(1.0, |m| m.gain)
    }

    fn heights(&self) -> (f64, f64) {
        range(self.local.iter().map(|p| p[2]))
    }
}

/// What nobody can see from the points of two faces: that one of them was moved.
fn as_given(proof: &mut Proof) {
    proof.judged_on.push(
        "The coordinates of both faces are taken as given, in one coordinate system. If either was fitted or moved by itself before, this result means nothing."
            .to_owned(),
    );
}

/// A proof without anything.
pub(super) fn empty(zone: bool, value: f64, points: usize) -> Proof {
    Proof {
        zone,
        whole: None,
        places: (None, None),
        missing: Vec::new(),
        loose: 0.0,
        beyond: 0.0,
        others: Vec::new(),
        one_setup: None,
        off_datum: None,
        judged_on: vec![between_points(points)],
        shape: None,
        rough: None,
        points: Vec::new(),
        at: Vec::new(),
        value,
    }
}

pub(super) fn no_plane(proof: &mut Proof, name: &str) {
    let text = format!("The points of {name} do not make a plane.");
    proof.missing.push(Gap::of(
        "surface_not_covered",
        text,
        format!("Measure {name} at nine places or more, up to its edges."),
    ));
}

/// Takes the surface of `face` and what it lacks into the proof.
fn take(proof: &mut Proof, face: &Face<'_>) -> Option<Surface> {
    let Some(mut s) = Surface::of(face) else {
        no_plane(proof, face.name);
        return None;
    };
    proof.missing.append(&mut s.missing);
    proof.judged_on.extend(s.judged_on.take());
    proof.beyond = proof.beyond.max(s.beyond);
    proof.hears(s.rough);
    // With a second face a bad place rests on how that one is.
    proof.shape = Some(if proof.shape.is_none() {
        Shape { words: "the surface between the points only leans, bows and twists".to_owned(), of_bad_too: false }
    } else {
        Shape { words: "both surfaces between their points only lean, bow and twist".to_owned(), of_bad_too: true }
    });
    Some(s)
}

/// Flatness. `value` is that of the check, and `least` whether it is the proven smallest zone of the
/// points.
pub fn flatness(face: &Face<'_>, value: f64, least: bool) -> Proof {
    let mut proof = empty(true, value, face.points.len());
    let Some(s) = take(&mut proof, face) else { return proof };
    if let Some(whole) = s.spread(s.axes[2]) {
        let low = Lin { at: 0.0, per_u: 0.0 };
        proof.whole = Some((low, Lin { at: whole.max(value), per_u: s.gain() - 1.0 }));
    }
    let (l, h) = s.heights();
    proof.at = face.points.to_vec();
    proof.points = s.local.iter().map(|p| p[2] - (l + h) / 2.0).collect();
    // In a zone of width w no point is more than w/2 from its middle, and no plane has a smaller sum
    // of squares than this one: w is at least twice the root of the mean square.
    let square = s.local.iter().map(|p| p[2] * p[2]).sum::<f64>() / s.local.len() as f64;
    let at = if least { value.max(2.0 * root(square)) } else { 2.0 * root(square) };
    proof.places.1 = Some(Lin { at, per_u: -1.0 });
    proof
}

/// The orientation of a face to one plane.
#[derive(Debug, Clone, Copy)]
pub struct Orientation {
    /// The angle between the two faces in radians.
    pub angle: f64,
    /// Whether somebody declared that the feature and the datum are two faces.
    pub separate: bool,
}

/// Parallelism, perpendicularity or angularity of `face` to `datum`, with the value of the check.
pub fn orientation(face: &Face<'_>, datum: &Face<'_>, to: Orientation, value: f64) -> Proof {
    let mut proof = empty(true, value, face.points.len());
    as_given(&mut proof);
    let Some(s) = take(&mut proof, face) else { return proof };
    let Some(d) = take(&mut proof, datum) else { return proof };
    // The normal of the datum is that of the whole of it, so what lacks there counts for a bad part
    // as well: seen on one end of a bent datum, a good face leans.
    let normal = d.axes[2];
    // The normal of the zone: at the angle to that of the datum, turned about it to the face.
    let (Ok(c), Ok(sine)) = (cos(to.angle), sin(to.angle)) else { return proof };
    let n = s.axes[2].map(|x| if dot(s.axes[2], normal) * c < 0.0 { -x } else { x });
    let k = dot(n, normal);
    let aside = unit([0, 1, 2].map(|i| n[i] - k * normal[i])).filter(|_| sine.abs() > 1e-9);
    let zone = match aside {
        Some(e) => [0, 1, 2].map(|i| c * normal[i] + sine * e[i]),
        None => normal,
    };
    if dot(zone, n) < 0.9 {
        proof.missing.push(Gap::of(
            "another_angle",
            "The face is far from the angle that is asked for.",
            "Check that these are the right face and the right datum.",
        ));
        return proof;
    }
    if to.angle.abs() < 0.17 && !to.separate {
        proof.off_datum = Some(face.points.iter().map(|p| dot(sub(*p, d.o), normal).abs()).fold(0.0, f64::max));
    }
    // The datum can be the plane of least squares, the one with the narrowest zone, or a table that
    // the part lies on. A table touches the highest places around the middle, so at the middle it is no
    // higher than the highest place, and nowhere below the face: from one corner to the opposite one it
    // leans by no more than twice the form to any plane that lies in it, as planes within the form do.
    // Two planes that both lie on the datum within its form differ by no more than twice the form over
    // the whole of it: `|a| L + |b| W <= 2 form` for a rectangle with the leans a and b. So over the
    // face, which reaches R and S the same ways, they differ by `|a| R + |b| S`, which is no more than
    // twice the form times the greater one of R/L and S/W. Where corners are missing it is the sum.
    // Each face lies in any of its frames.
    let lever = |faces: &[([V3; 2], [f64; 2])], g: &Model| {
        let over = |way: V3, (axes, half): &([V3; 2], [f64; 2])| {
            2.0 * (half[0] * dot(way, axes[0]).abs() + half[1] * dot(way, axes[1]).abs())
        };
        let one = |f: &Frame, face: &([V3; 2], [f64; 2])| {
            let axes = f.axes(&d);
            // Where the face stands up from the datum, its height counts for either way.
            let [a, b] = [0, 1].map(|k| (over(axes[k], face) + over(normal, face)) / f.size[k]);
            if g.whole {
                a.max(b)
            } else {
                a + b
            }
        };
        g.frames.iter().flat_map(|f| faces.iter().map(move |face| one(f, face))).fold(0.0, f64::max)
    };
    if let (true, Some(form), Some(g)) = (d.known, d.spread(normal), &d.model) {
        // The places that were measured, all of them.
        let half = [0, 1].map(|k| s.local.iter().map(|p| p[k].abs()).fold(0.0, f64::max));
        let far = lever(&[([s.axes[0], s.axes[1]], half)], g);
        let per_u = -(far / 4.0).max(1.0) - far * (g.gain - 1.0);
        proof.places.1 = Some(Lin { at: value - far * form, per_u });
    }
    if let (Some(whole), Some(form), Some(f), Some(g)) = (s.spread(zone), d.spread(normal), &s.model, &d.model) {
        let faces: Vec<_> = f.frames.iter().map(|f| (f.axes(&s), f.size)).collect();
        let far = lever(&faces, g);
        let per_u = (f.gain - 1.0) + far * (g.gain - 1.0);
        let high = Lin { at: whole.max(value) + far * form, per_u };
        proof.whole = Some((Lin { at: 0.0, per_u: 0.0 }, high));
    }
    let along: Vec<f64> = face.points.iter().map(|p| dot(*p, zone)).collect();
    let (l, h) = range(along.iter().copied());
    proof.at = face.points.to_vec();
    proof.points = along.iter().map(|x| x - (l + h) / 2.0).collect();
    proof
}

/// The distance of two faces that look away from each other or at each other. `opposite` when they
/// have to stand over each other, as for a thickness.
pub fn between(a: &Face<'_>, b: &Face<'_>, opposite: bool, value: f64) -> Proof {
    let mut proof = empty(false, value, a.points.len() + b.points.len());
    as_given(&mut proof);
    proof.at = a.points.iter().chain(b.points).copied().collect();
    let (Some(a), Some(b)) = (take(&mut proof, a), take(&mut proof, b)) else { return proof };
    let away = sub(b.o, a.o);
    let up = |n: V3| if dot(n, away) < 0.0 { n.map(|x| -x) } else { n };
    let (na, nb) = (up(a.axes[2]), up(b.axes[2]));
    if dot(na, nb) < 0.98 {
        proof.missing.push(Gap::of(
            "faces_not_parallel",
            "The two faces lean too far to each other to have one distance.",
            "Check that these are the right faces.",
        ));
        return proof;
    }
    // Whether they stand over each other: seen along `a`, the middles are nearer than half of what
    // the smaller one reaches.
    let over = (0..2).all(|k| {
        let e = a.axes[k];
        let reach = b.half[0] * dot(b.axes[0], e).abs() + b.half[1] * dot(b.axes[1], e).abs();
        dot(away, e).abs() <= 0.5 * a.half[k].min(reach) * 2.0
    });
    if opposite && !over {
        proof.missing.push(Gap::of(
            "faces_not_opposite",
            "The two faces do not stand over each other where they were measured, and a thickness is what is between them.",
            "Measure both faces over the same area.",
        ));
    }
    // The distance is taken along the one normal, the other, and the one between them.
    let mid = unit([0, 1, 2].map(|k| na[k] + nb[k])).unwrap_or(na);
    let mut whole: Option<(f64, f64)> = None;
    for n in [na, nb, mid] {
        let (Some(p), Some(q)) = (a.along(n), b.along(n)) else { continue };
        let (l, h) = whole.unwrap_or((value, value));
        whole = Some((l.min(q.0 - p.1), h.max(q.1 - p.0)));
    }
    if let Some((l, h)) = whole {
        let per_u = (a.gain() + b.gain()) / 2.0 - 1.0;
        proof.whole = Some((Lin { at: l, per_u: -per_u }, Lin { at: h, per_u }));
    }
    // Each point from the plane of the other face, where it stands over what was measured of that. The
    // other face is off its plane by no more than its form, which only the whole of it tells.
    let mut small: Option<f64> = None;
    let mut large: Option<f64> = None;
    for (of, to) in [(&a, &b), (&b, &a)] {
        let level = dot(to.o, to.axes[2]);
        let form = to.along(to.axes[2]).filter(|_| to.known).map(|(l, h)| (h - level).max(level - l));
        for p in &of.local {
            let w = sub([0, 1, 2].map(|k| of.o[k] + (0..3).map(|i| p[i] * of.axes[i][k]).sum::<f64>()), to.o);
            let d = dot(w, to.axes[2]).abs();
            proof.points.push(d);
            if let (Some(form), true) = (form, (0..2).all(|k| dot(w, to.axes[k]).abs() <= to.half[k])) {
                small = Some(small.map_or(d + form, |x: f64| x.min(d + form)));
                large = Some(large.map_or(d - form, |x: f64| x.max(d - form)));
            }
        }
    }
    let per_u = (a.gain() + b.gain()) / 2.0;
    proof.places = (small.map(|at| Lin { at, per_u }), large.map(|at| Lin { at, per_u: -per_u }));
    proof
}

/// The angle in radians between two directions, 0 to a right angle.
pub(super) fn lean(a: V3, b: V3) -> f64 {
    let c = cross(a, b);
    atan2(root(dot(c, c)), dot(a, b).abs()).unwrap_or(f64::NAN)
}
