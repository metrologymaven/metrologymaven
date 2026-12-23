//! A face in its parameter plane: which way round its loops run, and integrals over it.
//!
//! Each loop is followed with its angle carried on over a full turn. A loop that closes there
//! has an area, whose sign is its direction. One that goes round the surface has none: of two
//! the lower runs forward and the upper back, and a single one has the apex or the pole on its
//! left. Integrals are taken over the loops by Green's theorem, with Gauss points on the edges
//! themselves, so that a thin ring has the right sign.

use core::f64::consts::{FRAC_PI_2, PI, TAU};

use fid_geo_cad::{Body, Coedge, CurveDef, Sense, SurfaceDef};
use fid_geo_nurbs::{AnalyticCurve, AnalyticSurface, Curve, NurbsCurve, Surface, SurfaceDerivs, Uniqueness};

use super::geom::{cross, dist, dot, finite, grow, lerp, norm, sub, P3};

/// Points of an edge on a loop from which it is carried on.
const STEPS: usize = 16;
/// A radius below which a row of a surface is one point.
const POLE_M: f64 = 1e-8;
/// Nodes and weights of the Gauss rule with four points on `[-1, 1]`.
const G4: [(f64, f64); 4] = [
    (-0.861_136_311_594_052_6, 0.347_854_845_137_453_85),
    (-0.339_981_043_584_856_26, 0.652_145_154_862_546_1),
    (0.339_981_043_584_856_26, 0.652_145_154_862_546_1),
    (0.861_136_311_594_052_6, 0.347_854_845_137_453_85),
];

/// What the entity says about the part of its surface that it covers.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Hints {
    /// All loops are holes.
    pub holes_only: bool,
    /// The range of the first and of the second parameter, on a sphere or a torus.
    pub span: [Option<[f64; 2]>; 2],
}

/// Where a leg of a loop runs.
#[derive(Debug, Clone, Copy)]
enum Course<'a> {
    /// Along an edge, from one of its parameters to the other.
    Edge { curve: &'a CurveDef, trim: Option<&'a NurbsCurve>, from: f64, to: f64 },
    /// Straight in the parameter plane, where the loop goes through a pole.
    Straight,
}

/// A part of a loop over `[0, 1]`, with points on it that are carried on over full turns.
#[derive(Debug, Clone)]
struct Leg<'a> {
    course: Course<'a>,
    anchors: Vec<[f64; 2]>,
}

/// A loop in the parameter plane, in the direction of the body.
#[derive(Debug, Clone)]
struct Way<'a> {
    legs: Vec<Leg<'a>>,
    /// Turns along and across.
    turns: [i64; 2],
    area: f64,
    /// It passes two poles, so its direction was taken as it is.
    trusted: bool,
    /// It runs along a seam both ways, so it is closed in the parameter plane and goes round the
    /// face and nothing else.
    seam: bool,
}

impl Way<'_> {
    fn mean(&self, k: usize) -> f64 {
        {
            let all = || self.legs.iter().flat_map(|l| &l.anchors);
            all().map(|p| p[k]).sum::<f64>() / all().count().max(1) as f64
        }
    }
}

/// What a face looks like from far away.
#[derive(Debug, Clone, Copy)]
pub(super) struct Moments {
    c: P3,
    /// The integral of the normal, and of the place times the normal.
    area: P3,
    first: [P3; 3],
}

impl Moments {
    /// As [`Chart::view`], with an error of the square of size over distance.
    pub fn view(&self, q: P3) -> f64 {
        let d = sub(self.c, q);
        let l = norm(d);
        let trace: f64 = (0..3).map(|k| self.first[k][k]).sum();
        let along: f64 = (0..3).map(|k| d[k] * dot(self.first[k], d)).sum();
        (dot(self.area, d) + trace - 3.0 * along / (l * l)) / (l * l * l) / (2.0 * TAU)
    }
}

/// A face with its loops in the parameter plane.
#[derive(Debug, Clone)]
pub(super) struct Chart<'a> {
    surface: &'a SurfaceDef,
    /// The second parameter is the periodic one, and stands first here.
    swapped: bool,
    periods: [Option<f64>; 2],
    /// The rectangle of a surface that is closed by itself.
    whole: Option<[[f64; 2]; 2]>,
    ways: Vec<Way<'a>>,
    /// Loops that must run the other way for the face to lie on their left.
    pub flips: Vec<bool>,
    pub outer: Option<usize>,
    /// False where neither the loops nor the surface decide.
    pub certain: bool,
    /// The parameter across from which integrals are taken.
    from: f64,
    /// That parameter is a pole.
    at_pole: bool,
    reversed: bool,
}

fn eval(s: &SurfaceDef, u: f64, v: f64) -> Option<SurfaceDerivs> {
    if let Some(a) = s.as_analytic() {
        return a.eval(u, v, 1).ok();
    }
    let n = s.as_nurbs()?;
    let ((u0, u1), (v0, v1)) = n.domain();
    let wrap = |x: f64, lo: f64, hi: f64, periodic: bool| {
        let x = if periodic { x - ((x - lo) / (hi - lo)).floor() * (hi - lo) } else { x };
        x.clamp(lo, hi)
    };
    n.eval(wrap(u, u0, u1, n.periodic_u()), wrap(v, v0, v1, n.periodic_v()), 1).ok()
}

impl<'a> Chart<'a> {
    /// The chart of face `ix`; `None` when an edge has no place on the surface.
    pub fn new(body: &'a Body, ix: usize, hints: &Hints) -> Option<Chart<'a>> {
        let c = Chart::of(body, ix, hints, false)?;
        // On a torus the rings of a band may go round either way; they stand along the chart.
        let across = |w: &Way<'_>| w.turns[0] == 0 && w.turns[1] != 0;
        if c.ways.iter().any(across) && c.periods.iter().all(Option::is_some) {
            return Chart::of(body, ix, hints, true);
        }
        Some(c)
    }

    /// As [`Chart::new`]; `other` puts the second parameter first where both are periodic.
    fn of(body: &'a Body, ix: usize, hints: &Hints, other: bool) -> Option<Chart<'a>> {
        let face = body.faces().get(ix)?;
        let surface = face.surface();
        let (mut periods, mut domain) = match (surface.as_analytic(), surface.as_nurbs()) {
            (Some(AnalyticSurface::Plane(_)), _) => ([None, None], None),
            (Some(AnalyticSurface::Sphere(_)), _) => ([Some(TAU), None], Some([[0.0, TAU], [-FRAC_PI_2, FRAC_PI_2]])),
            (Some(AnalyticSurface::Torus(_)), _) => ([Some(TAU), Some(TAU)], Some([[0.0, TAU], [0.0, TAU]])),
            (Some(_), _) => ([Some(TAU), None], None),
            (_, Some(n)) => {
                let ((u0, u1), (v0, v1)) = n.domain();
                ([n.periodic_u().then_some(u1 - u0), n.periodic_v().then_some(v1 - v0)], Some([[u0, u1], [v0, v1]]))
            }
            _ => return None,
        };
        let swapped = periods[1].is_some() && (periods[0].is_none() || other);
        if swapped {
            periods.reverse();
            if let Some(d) = domain.as_mut() {
                d.reverse();
            }
        }
        let mut c = Chart {
            surface,
            swapped,
            periods,
            whole: if hints.holes_only || face.loops().is_empty() { domain } else { None },
            ways: Vec::new(),
            flips: vec![false; face.loops().len()],
            outer: None,
            certain: true,
            from: 0.0,
            at_pole: false,
            reversed: face.sense() == Sense::Reversed,
        };
        for &l in face.loops() {
            let coedges: Option<Vec<&Coedge>> = body.r#loop(l)?.coedges().iter().map(|&c| body.coedge(c)).collect();
            let way = c.way(body, &coedges?)?;
            c.ways.push(way);
        }
        c.decide(domain, hints);
        c.settle();
        Some(c)
    }

    /// The parameters of the surface in the order of this chart.
    fn uv(&self, p: [f64; 2]) -> [f64; 2] {
        if self.swapped {
            [p[1], p[0]]
        } else {
            p
        }
    }

    /// 1 when the left of a loop on its face is the left in this chart, else -1: in a swapped
    /// chart, and on a face that lies against its surface, it is the right.
    fn left(&self) -> f64 {
        if self.swapped != self.reversed {
            -1.0
        } else {
            1.0
        }
    }

    pub fn at(&self, p: [f64; 2]) -> Option<SurfaceDerivs> {
        let [u, v] = self.uv(p);
        eval(self.surface, u, v)
    }

    /// Whether the row of the surface through `p` is one point.
    fn pole(&self, p: [f64; 2]) -> bool {
        let Some(period) = self.periods[0] else { return false };
        let Some(d) = self.at(p) else { return false };
        let along = if self.swapped { d.sv } else { d.su };
        along.is_some_and(|a| norm(a) * period <= TAU * POLE_M)
    }

    /// The course of a use of an edge.
    fn course(&self, body: &'a Body, c: &'a Coedge) -> Option<Course<'a>> {
        let edge = body.edge(c.edge())?;
        let [a, b] = edge.param_range();
        let (from, to) = if c.sense() == Sense::Same { (a, b) } else { (b, a) };
        let trim = if self.surface.as_nurbs().is_some() { Some(c.pcurve()?.as_nurbs()?) } else { None };
        Some(Course::Edge { curve: edge.curve()?, trim, from, to })
    }

    /// Whether the course is a straight line of a plane.
    fn straight(&self, c: &Course<'_>) -> bool {
        match c {
            Course::Straight => true,
            Course::Edge { curve, .. } => {
                matches!(self.surface.as_analytic(), Some(AnalyticSurface::Plane(_)))
                    && curve.as_analytic().is_some_and(|a| matches!(a, AnalyticCurve::Line(_)))
            }
        }
    }

    /// The point of an edge at `s` in `[0, 1]`, whether its place along is open, and how fast it
    /// moves.
    fn place(&self, c: &Course<'_>, s: f64) -> Option<([f64; 2], bool, [f64; 2])> {
        let Course::Edge { curve, trim, from, to } = c else { return None };
        let t = if s == 1.0 { *to } else { from + s * (to - from) };
        let (uv, open, rate) = if let Some(n) = trim {
            let d = n.eval(t, 1).ok()?;
            let r = d.d1?;
            ([d.p[0], d.p[1]], false, [r[0], r[1]])
        } else {
            let a = self.surface.as_analytic()?;
            let d = match (curve.as_analytic(), curve.as_nurbs()) {
                (Some(a), _) => a.eval(t, 1).ok()?,
                (_, Some(n)) => n.eval(t, 1).ok()?,
                _ => return None,
            };
            let f = a.invert(d.p).ok()?;
            let e = a.eval(f.u, f.v, 1).ok()?;
            let (su, sv, r) = (e.su?, e.sv?, d.d1?);
            let (g, h, k) = (dot(su, su), dot(su, sv), dot(sv, sv));
            let det = g * k - h * h;
            let (p, q) = (dot(su, r), dot(sv, r));
            let rate = if det > 1e-20 * k * k { [(k * p - h * q) / det, (g * q - h * p) / det] } else { [0.0, q / k] };
            ([f.u, f.v], f.uniqueness == Uniqueness::NonUnique, rate)
        };
        let rate = rate.map(|x| x * (to - from));
        let (p, rate) = if self.swapped { ([uv[1], uv[0]], [rate[1], rate[0]]) } else { (uv, rate) };
        Some((p, open || self.pole(p), rate))
    }

    /// The point of a leg at `s`, carried on over full turns, and how fast it moves.
    fn on(&self, l: &Leg<'_>, s: f64) -> Option<([f64; 2], [f64; 2])> {
        let n = l.anchors.len().checked_sub(1)?;
        let at = (s * n as f64).clamp(0.0, n as f64);
        let i = (at.floor() as usize).min(n.saturating_sub(1));
        let (a, b) = (*l.anchors.get(i)?, *l.anchors.get(i + 1)?);
        let near = [0, 1].map(|k| a[k] + (at - i as f64) * (b[k] - a[k]));
        if matches!(l.course, Course::Straight) {
            return Some((near, [0, 1].map(|k| (b[k] - a[k]) * n as f64)));
        }
        let (mut p, _, rate) = self.place(&l.course, s)?;
        for k in 0..2 {
            if let Some(period) = self.periods[k] {
                p[k] += ((near[k] - p[k]) / period).round() * period;
            }
        }
        Some((p, rate))
    }

    /// Equal panels of `[0, 1]` that a rule of four points is exact enough on.
    fn panels(&self, l: &Leg<'_>) -> usize {
        match &l.course {
            c if self.straight(c) => 1,
            Course::Edge { curve, trim, .. } => {
                let spans = |n: &NurbsCurve| n.ctrl().len().saturating_sub(n.degree());
                let own = curve.as_nurbs().map_or(1, spans).max(trim.map_or(1, spans));
                own.clamp(8, 64)
            }
            Course::Straight => 1,
        }
    }

    /// The points of a use of an edge, each with whether its place along is open.
    fn samples(&self, c: &Course<'_>) -> Option<Vec<([f64; 2], bool)>> {
        let n = if self.straight(c) { 1 } else { STEPS };
        (0..=n).map(|i| self.place(c, i as f64 / n as f64).map(|p| (p.0, p.1))).collect()
    }

    /// One loop, carried on over full turns.
    fn way(&self, body: &'a Body, coedges: &[&'a Coedge]) -> Option<Way<'a>> {
        let mut courses: Vec<Course<'a>> = coedges.iter().map(|c| self.course(body, c)).collect::<Option<_>>()?;
        let mut parts: Vec<Vec<([f64; 2], bool)>> = courses.iter().map(|c| self.samples(c)).collect::<Option<_>>()?;
        // Begin after a pole, where the angle is open.
        let ends_at_pole = |p: &Vec<([f64; 2], bool)>| p.last().is_some_and(|q| q.1);
        let poles = parts.iter().filter(|p| ends_at_pole(p)).count();
        if let Some(i) = parts.iter().position(ends_at_pole) {
            let n = parts.len();
            parts.rotate_left((i + 1) % n);
            courses.rotate_left((i + 1) % n);
        }
        // Points at a pole take the angle of their neighbour.
        for p in &mut parts {
            let known: Vec<(usize, f64)> =
                p.iter().enumerate().filter(|(_, q)| !q.1).map(|(i, q)| (i, q.0[0])).collect();
            for (i, q) in p.iter_mut().enumerate() {
                if q.1 {
                    if let Some((_, u)) = known.iter().min_by_key(|(k, _)| k.abs_diff(i)) {
                        q.0[0] = *u;
                    }
                }
            }
        }
        let near = |x: f64, to: f64, p: Option<f64>| p.map_or(x, |p| x + ((to - x) / p).round() * p);
        let middle = {
            let n: usize = parts.iter().map(Vec::len).sum();
            parts.iter().flatten().map(|q| q.0[1]).sum::<f64>() / n.max(1) as f64
        };
        let mut points: Vec<[f64; 2]> = Vec::new();
        let mut legs: Vec<Leg<'a>> = Vec::new();
        let mut trusted = false;
        let mut after_pole = false;
        for (part, course) in parts.iter().zip(courses) {
            let start = points.len();
            for (i, (q, open)) in part.iter().enumerate() {
                let mut q = *q;
                if let Some(&last) = points.last() {
                    q[1] = near(q[1], last[1], self.periods[1]);
                    if let (0, true, Some(p)) = (i, after_pole, self.periods[0]) {
                        // Between two poles the direction of the loop says which side is meant.
                        trusted = true;
                        let turns = (q[0] - last[0]) / p;
                        let k = if (last[1] > middle) == (self.left() > 0.0) {
                            (turns + 1e-9).floor() + 1.0
                        } else {
                            (turns - 1e-9).ceil() - 1.0
                        };
                        q[0] -= k * p;
                    } else {
                        q[0] = near(q[0], last[0], self.periods[0]);
                    }
                }
                points.push(q);
                after_pole = *open;
            }
            let anchors = points.get(start..)?.to_vec();
            if let (Some(&a), Some(&b)) = (points.get(start.wrapping_sub(1)), anchors.first()) {
                legs.push(Leg { course: Course::Straight, anchors: vec![a, b] });
            }
            legs.push(Leg { course, anchors });
        }
        let (&first, &last) = (points.first()?, points.last()?);
        let turns = [0, 1].map(|k| match self.periods[k] {
            Some(p) if poles == 0 || k == 1 => ((last[k] - first[k]) / p).round() as i64,
            _ => 0,
        });
        if turns == [0, 0] {
            legs.push(Leg { course: Course::Straight, anchors: vec![last, first] });
        }
        legs.retain(|l| !matches!(l.course, Course::Straight) || l.anchors.first() != l.anchors.last());
        let mut area = 0.0;
        for l in &legs {
            self.along(l, self.panels(l), &mut |p, d| {
                area += 0.5 * ((p[0] - first[0]) * d[1] - (p[1] - first[1]) * d[0]);
                Some(())
            })?;
        }
        (area.is_finite() && points.iter().all(|p| p[0].is_finite() && p[1].is_finite())).then_some(Way {
            legs,
            turns,
            area,
            trusted,
            seam: coedges.iter().any(|c| coedges.iter().any(|d| c.edge() == d.edge() && c.sense() != d.sense())),
        })
    }

    /// Calls `f` with the Gauss points of a leg and the way that each stands for.
    fn along(&self, l: &Leg<'_>, panels: usize, f: &mut dyn FnMut([f64; 2], [f64; 2]) -> Option<()>) -> Option<()> {
        let h = 1.0 / panels.max(1) as f64;
        for i in 0..panels.max(1) {
            for (x, w) in G4 {
                let (p, r) = self.on(l, h * (i as f64 + 0.5 + 0.5 * x))?;
                f(p, r.map(|r| 0.5 * h * w * r))?;
            }
        }
        Some(())
    }

    /// Which end of the surface across its period is one point: below, above.
    fn poles(&self, domain: Option<[[f64; 2]; 2]>, hints: &Hints) -> [Option<f64>; 2] {
        match self.surface.as_analytic() {
            Some(AnalyticSurface::Cone(c)) => {
                let tan = fid_num::f::tan(c.half_angle()).unwrap_or(f64::NAN);
                [Some(-c.radius() / tan), None]
            }
            Some(AnalyticSurface::Sphere(_)) => {
                let (lo, hi) = hints.span[1].map_or((-FRAC_PI_2, FRAC_PI_2), |s| (s[0], s[1]));
                [(lo < 1e-7 - FRAC_PI_2).then_some(-FRAC_PI_2), (hi > FRAC_PI_2 - 1e-7).then_some(FRAC_PI_2)]
            }
            Some(_) => [None, None],
            None => match domain {
                Some([[a, b], ends]) => {
                    ends.map(|v| [0.13, 0.58].iter().all(|s| self.pole([a + s * (b - a), v])).then_some(v))
                }
                None => [None, None],
            },
        }
    }

    fn decide(&mut self, domain: Option<[[f64; 2]; 2]>, hints: &Hints) {
        let left = self.left();
        self.from = self.ways.first().map_or(0.0, |w| w.mean(1));
        if let Some([_, v]) = self.whole {
            self.from = v[0];
        }
        let around: Vec<usize> =
            self.ways.iter().enumerate().filter(|(_, w)| w.turns != [0, 0]).map(|(i, _)| i).collect();
        let largest = self
            .ways
            .iter()
            .enumerate()
            .filter(|(_, w)| w.turns == [0, 0])
            .max_by(|a, b| a.1.area.abs().total_cmp(&b.1.area.abs()))
            .map(|(i, _)| i);
        let alone = around.is_empty() && self.whole.is_none();
        if alone {
            self.outer = largest;
        }
        for (i, w) in self.ways.iter().enumerate() {
            if w.turns != [0, 0] {
                continue;
            }
            if w.trusted {
                // Twice the same way between the poles is a seam, and the face is all there is.
                let full = match (self.periods[0], domain) {
                    (Some(p), Some([_, [a, b]])) => (w.area.abs() - p * (b - a)).abs() <= 1e-6 * p * (b - a),
                    _ => false,
                };
                self.certain &= full;
                continue;
            }
            let want = if alone && Some(i) == largest { left } else { -left };
            if let Some(f) = self.flips.get_mut(i) {
                *f = w.area * want < 0.0;
            }
        }
        let poles = self.poles(domain, hints);
        // A loop round the surface runs forward when what is above it belongs to the face.
        let mut set = |i: usize, k: usize, forward: bool| {
            if let (Some(w), Some(f)) = (self.ways.get(i), self.flips.get_mut(i)) {
                *f = (w.turns[k] > 0) != forward;
            }
        };
        match around.as_slice() {
            [] => {}
            &[i, j] => {
                let k = usize::from(self.ways.iter().enumerate().any(|(n, w)| (n == i || n == j) && w.turns[0] == 0));
                let across = 1 - k;
                let place = |i: usize| {
                    let x = self.ways.get(i).map_or(f64::NAN, |w| w.mean(across));
                    match (self.periods[across], hints.span[if self.swapped { k } else { across }]) {
                        (None, _) => Some(x),
                        (Some(p), Some([lo, _])) => Some(x - ((x - lo + 1e-7) / p).floor() * p),
                        _ => None,
                    }
                };
                let both = self.ways.iter().enumerate().filter(|(n, _)| *n == i || *n == j);
                let simple = both.clone().all(|(_, w)| w.turns[across] == 0 && w.turns[k].abs() == 1);
                match (place(i), place(j)) {
                    (Some(a), Some(b)) if simple && a != b => {
                        // Left of a way forward along the first parameter is up, along the
                        // second it is down.
                        let up = (left > 0.0) == (k == 0);
                        set(i, k, (a < b) == up);
                        set(j, k, (b < a) == up);
                    }
                    _ => self.certain = false,
                }
            }
            &[i] => match poles {
                [Some(v), None] => {
                    set(i, 0, left < 0.0);
                    (self.from, self.at_pole) = (v, true);
                }
                [None, Some(v)] => {
                    set(i, 0, left > 0.0);
                    (self.from, self.at_pole) = (v, true);
                }
                [low, high] => {
                    self.certain = false;
                    let forward = self.ways.get(i).is_some_and(|w| w.turns[0] > 0) == (left > 0.0);
                    if let Some(v) = if forward { high } else { low } {
                        (self.from, self.at_pole) = (v, true);
                    }
                }
            },
            _ => self.certain = false,
        }
    }

    /// Whether the body has a loop the wrong way round where nothing but the face can be meant: one
    /// that is cut open by a seam, or a single ring about a pole.
    pub fn against(&self) -> bool {
        let clear = |w: &Way<'_>| (w.seam && !w.trusted && w.turns == [0, 0]) || (self.at_pole && w.turns[0] != 0);
        self.certain && self.ways.iter().zip(&self.flips).any(|(w, &f)| f && clear(w))
    }

    /// The directions as the body has them: a solid keeps those of the file.
    pub fn as_given(&mut self) {
        self.flips.iter_mut().for_each(|f| *f = false);
        self.settle();
    }

    /// Puts the two rings of a band that is periodic across, too, where the upper one follows
    /// the lower within one period: their directions say which part of the surface is between
    /// them.
    fn settle(&mut self) {
        let Some(period) = self.periods[1] else { return };
        let up = self.left() > 0.0;
        let mut rings = self.ways.iter_mut().zip(&self.flips).filter(|(w, _)| w.turns[0] != 0);
        let (Some(a), Some(b), None) = (rings.next(), rings.next(), rings.next()) else { return };
        let lower = |r: &(&mut Way<'_>, &bool)| ((r.0.turns[0] > 0) != *r.1) == up;
        let (low, high) = match (lower(&a), lower(&b)) {
            (true, false) => (a.0, b.0),
            (false, true) => (b.0, a.0),
            _ => return,
        };
        let by = -((high.mean(1) - low.mean(1)) / period).floor() * period;
        for p in high.legs.iter_mut().flat_map(|l| &mut l.anchors) {
            p[1] += by;
        }
        self.from = low.mean(1);
    }

    /// Whether the loops go round something: as many rings one way as the other, or one round a
    /// pole.
    fn bounded(&self) -> bool {
        let way = |(w, &f): (&Way<'_>, &bool)| if f { -w.turns[0] } else { w.turns[0] };
        let net: i64 = self.ways.iter().zip(&self.flips).map(way).sum();
        self.whole.is_some() || net == 0 || (net.abs() == 1 && self.at_pole)
    }

    /// The pole that the face reaches without an edge.
    #[cfg(test)]
    pub fn reached_pole(&self) -> Option<[f64; 2]> {
        self.at_pole.then_some([0.0, self.from])
    }

    /// The parts that the integrals of the face are the sum of: its loops, or `None` for the
    /// face as a whole where they do not each go round an area.
    pub fn parts(&self) -> Vec<Option<usize>> {
        if self.whole.is_none() && self.ways.iter().all(|w| w.turns == [0, 0]) {
            (0..self.ways.len()).map(Some).collect()
        } else {
            vec![None]
        }
    }

    /// The loops of a part, each with whether it ought to run the other way.
    fn ways(&self, part: Option<usize>) -> impl Iterator<Item = (&Way<'a>, bool)> + '_ {
        let all = self.ways.iter().zip(&self.flips).enumerate();
        all.filter(move |(i, _)| part.map_or(true, |p| p == *i)).map(|(_, (w, &f))| (w, f))
    }

    /// A box that holds a part of the face.
    pub fn bounds(&self, part: Option<usize>) -> Option<[P3; 2]> {
        let mut b = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
        let ball = |b: &mut [P3; 2], c: P3, r: f64| {
            grow(b, c.map(|x| x - r));
            grow(b, c.map(|x| x + r));
        };
        match (self.surface.as_analytic(), self.surface.as_nurbs()) {
            (Some(AnalyticSurface::Sphere(_) | AnalyticSurface::Torus(_)), _) => {
                let (p, q) = (eval(self.surface, 0.0, 0.0)?.p, eval(self.surface, PI, 0.0)?.p);
                ball(&mut b, lerp(p, q, 0.5), 0.5 * dist(p, q));
            }
            (_, Some(n)) => n.ctrl().iter().for_each(|&p| grow(&mut b, p)),
            _ => {
                // Through each point of the others runs a straight line that ends at the edges,
                // or at the apex.
                let rings = self.ways.iter().filter(|w| w.turns[0] != 0).count();
                if let ([Some(v), _], true) = (self.poles(None, &Hints::default()), rings == 1) {
                    grow(&mut b, self.at([0.0, v])?.p);
                }
                for l in self.ways(part).flat_map(|(w, _)| &w.legs) {
                    let Course::Edge { curve, from, to, .. } = l.course else { continue };
                    let at = |t: f64| curve.as_analytic()?.eval(t, 0).ok().map(|d| d.p);
                    match (curve.as_analytic(), curve.as_nurbs()) {
                        (Some(AnalyticCurve::Line(_)), _) => {
                            grow(&mut b, at(from)?);
                            grow(&mut b, at(to)?);
                        }
                        (Some(_), _) => {
                            let c = lerp(at(0.0)?, at(PI)?, 0.5);
                            ball(&mut b, c, dist(c, at(0.0)?).max(dist(c, at(FRAC_PI_2)?)));
                        }
                        (_, Some(n)) => n.ctrl().iter().for_each(|&p| grow(&mut b, p)),
                        _ => return None,
                    }
                }
            }
        }
        b.iter().all(|p| finite(*p)).then_some(b)
    }

    /// Points on the edges of the face, or all over one that has none.
    pub fn points(&self) -> Vec<P3> {
        let mut out = Vec::new();
        for l in self.ways.iter().flat_map(|w| &w.legs) {
            if matches!(l.course, Course::Edge { .. }) {
                let at = |i: u32| Some(self.at(self.on(l, f64::from(i) / 4.0)?.0)?.p);
                out.extend((0..4).filter_map(at));
            }
        }
        if let Some([[a, b], [c, d]]) = self.whole {
            let at = |i: u32| {
                let (s, t) = (f64::from(i % 8) / 8.0, (f64::from(i / 8) + 0.5) / 4.0);
                Some(self.at([a + s * (b - a), c + t * (d - c)])?.p)
            };
            out.extend((0..32).filter_map(at));
        }
        out
    }

    /// The integral of `g(point, normal)` over the face as its loops ought to run, the normal
    /// being that of the face with the length of the parameter area. Of one `part`, or of all.
    pub fn integral(&self, part: Option<usize>, g: &dyn Fn(P3, P3) -> f64) -> Option<f64> {
        if !self.bounded() {
            return None;
        }
        let side = if self.reversed { -1.0 } else { 1.0 };
        let left = self.left();
        let cells = |a: f64, b: f64| -> Vec<f64> {
            let mut at = vec![a];
            if let Some(n) = self.surface.as_nurbs() {
                let k = if self.swapped { n.knots_u() } else { n.knots_v() };
                let (lo, hi) = (a.min(b), a.max(b));
                let mut inner: Vec<f64> =
                    k.multiplicities().iter().map(|m| m.0).filter(|&x| x > lo && x < hi).collect();
                let every = inner.len() / 64 + 1;
                inner = inner.into_iter().step_by(every).collect();
                if b < a {
                    inner.reverse();
                }
                at.extend(inner);
            } else {
                let n = ((b - a).abs() / 0.8).ceil().clamp(1.0, 8.0);
                let trig =
                    matches!(self.surface.as_analytic(), Some(AnalyticSurface::Sphere(_) | AnalyticSurface::Torus(_)));
                if trig {
                    at.extend((1..n as usize).map(|i| a + (b - a) * i as f64 / n));
                }
            }
            at.push(b);
            at
        };
        let inner = |along: f64, to: f64| -> Option<f64> {
            let mut sum = 0.0;
            for w in cells(self.from, to).windows(2) {
                let (a, b) = (*w.first()?, *w.last()?);
                for (x, weight) in G4 {
                    let d = self.at([along, 0.5 * (a + b) + 0.5 * (b - a) * x])?;
                    sum += 0.5 * (b - a) * weight * g(d.p, cross(d.su?, d.sv?));
                }
            }
            Some(sum)
        };
        let mut total = 0.0;
        if let Some([[a, b], [_, top]]) = self.whole {
            let n = 4 * STEPS;
            for i in 0..n {
                let h = (b - a) / n as f64;
                total += h * inner(a + h * (i as f64 + 0.5), top)?;
            }
        }
        for (w, flip) in self.ways(part) {
            let turn = if flip { left } else { -left };
            for l in &w.legs {
                self.along(l, self.panels(l), &mut |p, d| {
                    if d[0] != 0.0 {
                        total += turn * d[0] * inner(p[0], p[1])?;
                    }
                    Some(())
                })?;
            }
        }
        let total = side * total;
        total.is_finite().then_some(total)
    }

    pub fn volume(&self, o: P3) -> Option<f64> {
        self.integral(None, &|p, n| dot(sub(p, o), n) / 3.0)
    }

    pub fn area(&self) -> Option<f64> {
        self.integral(None, &|_, n| norm(n)).map(f64::abs)
    }

    /// The moments of a part of the face about `c`.
    pub fn moments(&self, part: Option<usize>, c: P3) -> Option<Moments> {
        let mut m = Moments { c, area: [0.0; 3], first: [[0.0; 3]; 3] };
        for (j, a) in m.area.iter_mut().enumerate() {
            *a = self.integral(part, &|_, n| n[j])?;
        }
        for (i, row) in m.first.iter_mut().enumerate() {
            for (j, t) in row.iter_mut().enumerate() {
                *t = self.integral(part, &|p, n| (p[i] - c[i]) * n[j])?;
            }
        }
        Some(m)
    }

    /// The share of a full view that a part of the face takes from `q`, with the sign of its side. The
    /// panels are halved until each is smaller than its distance from `q`. `None` where `q` lies
    /// on the surface.
    pub fn view(&self, part: Option<usize>, q: P3) -> Option<f64> {
        const DEEPEST: u32 = 40;
        if !self.bounded() {
            return None;
        }
        let side = if self.reversed { -1.0 } else { 1.0 };
        let left = self.left();
        // The integral across at one place along: the sum, and the largest ratio of how fast the
        // surface moves along to the distance.
        let across = |along: f64, to: f64| -> Option<(f64, f64)> {
            let (mut sum, mut fast) = (0.0, 0.0f64);
            let mut stack = vec![(self.from, to, 0)];
            while let Some((a, b, depth)) = stack.pop() {
                let mid = 0.5 * (a + b);
                let d = self.at([along, mid])?;
                let (over, by) = if self.swapped { (d.su?, d.sv?) } else { (d.sv?, d.su?) };
                let far = dist(d.p, q);
                let size = (b - a).abs();
                let curved = !matches!(self.surface.as_analytic(), Some(AnalyticSurface::Plane(_))) && size > 0.8;
                if norm(over) * size > far || (curved && depth < 3) {
                    if depth >= DEEPEST {
                        return None;
                    }
                    stack.push((a, mid, depth + 1));
                    stack.push((mid, b, depth + 1));
                    continue;
                }
                fast = fast.max(norm(by) / far);
                for (x, w) in G4 {
                    let d = self.at([along, mid + 0.5 * (b - a) * x])?;
                    let r = sub(d.p, q);
                    let l = norm(r);
                    sum += 0.5 * (b - a) * w * dot(r, cross(d.su?, d.sv?)) / (l * l * l);
                }
            }
            Some((sum, fast))
        };
        let mut total = 0.0;
        let mut walk = |turn: f64, l: &Leg<'_>| -> Option<()> {
            let n = self.panels(l);
            let mut stack: Vec<(f64, f64, u32)> =
                (0..n).map(|i| (i as f64 / n as f64, (i + 1) as f64 / n as f64, 0)).collect();
            while let Some((a, b, depth)) = stack.pop() {
                let mid = 0.5 * (a + b);
                let (p, r) = self.on(l, mid)?;
                if r[0] == 0.0 && self.straight(&l.course) {
                    continue;
                }
                let (_, fast) = across(p[0], p[1])?;
                let d = self.at(p)?;
                let over = if self.swapped { d.su? } else { d.sv? };
                let far = dist(d.p, q);
                if (r[0] * (b - a)).abs() * fast > 1.0 || (r[1] * (b - a)).abs() * norm(over) > far {
                    if depth >= DEEPEST {
                        return None;
                    }
                    stack.push((a, mid, depth + 1));
                    stack.push((mid, b, depth + 1));
                    continue;
                }
                for (x, w) in G4 {
                    let (p, r) = self.on(l, mid + 0.5 * (b - a) * x)?;
                    total += turn * 0.5 * (b - a) * w * r[0] * across(p[0], p[1])?.0;
                }
            }
            Some(())
        };
        if let Some([[a, b], [_, top]]) = self.whole {
            // Backwards along the far side: the rectangle is on the left of that.
            let anchors = (0..=STEPS).map(|i| [b + (a - b) * i as f64 / STEPS as f64, top]).collect();
            walk(-1.0, &Leg { course: Course::Straight, anchors })?;
        }
        for (w, flip) in self.ways(part) {
            for l in &w.legs {
                walk(if flip { left } else { -left }, l)?;
            }
        }
        let total = side * total / (2.0 * TAU);
        total.is_finite().then_some(total)
    }
}
