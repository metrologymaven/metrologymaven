//! Which part of its surface a face is, where the surface has no end.
//!
//! A bound divides a ball, a ring or a closed spline surface into two parts, and both are finite. The sense
//! of the face says which one is meant, so with the wrong sense the face is the other part, seen from its
//! other side. The bound alone does not show that: a corner ball becomes nearly a whole ball. Three things do:
//! - **A seam.** An edge that the face uses twice lies inside the face, so that the face goes on at both
//!   sides of it.
//! - **The end of a tube.** A spline surface that is closed in one direction has two ends in the other. A
//!   face goes up to one only when the surface is one point there or a bound runs along it.
//! - **A smooth edge.** Two faces that go on in one direction there become, with one of them turned, a fold:
//!   both lie on the same side of their edge. A solid has no edge of that kind, except as a knife.
//!
//! And one thing shows it of several faces together: two faces of one solid never lie on the same place of the
//! same surface. When a ball is cut into two faces and both have the wrong sense, each of them is the other
//! part of the ball, and the two overlap. Patches of a ball that overlap by less than an edge may lie aside are
//! common in files of loose faces, and say nothing.
//!
//! A face with none of them is `open`. The smaller part is taken for what is meant: with the flag of such a face
//! turned it would be the larger one, and no comparison is made with that. (A true larger part with a wrong
//! flag is then read as the smaller one: a hollow in the place of a knob.) Of two halves nothing can be
//! told, since a bump on a block and a hollow in it are both sound: that is said to the user.

use std::collections::{BTreeMap, BTreeSet};

use fid_geo_cad::{
    classify_uv, Body, CoedgeIx, CurveDef, EdgeIx, FaceIx, Pcurves, Sense, TrimClass, TrimCurve, TrimIndex,
    DEFAULT_TOL_M,
};
use fid_geo_nurbs::{AnalyticSurface, Curve, Surface};

use crate::geom::place::{cross, dot, sub};

/// Two faces fold, or go on smoothly, when the angle between their directions away from the edge is within
/// about 2 degrees of 0, or of 180 [unverified: a choice of this program].
const ALONG: f64 = 0.9994;
/// Where an edge is looked at, as parts of its range.
const PLACES: [f64; 3] = [0.25, 0.5, 0.75];
/// How far beside a seam is looked, as a part of the period.
const BESIDE: f64 = 1e-3;
/// How near to its end, as a part of the tube, a place must be to say anything about it.
const NEAR_END: f64 = 0.2;
/// Points in each direction at which the size of a part is told.
const GRID: [usize; 2] = [24, 16];
/// How far from half a part is still told as half.
const HALF: f64 = 0.03;
/// Two surfaces no further apart than this, in metres, are one.
const SAME_M: f64 = 1e-7;
/// Surfaces are looked up by their numbers in steps of this; no step of a drawing is a multiple of it.
const CELL_M: f64 = 1.37e-6;
/// How deep a point has to lie in two faces, in metres, to be in both: as far as an edge may lie aside.
const DEEP_M: f64 = 2.5e-4;
/// The grid on the part of the surface that one face goes over, and up to how many faces it is made for.
const OWN: [usize; 2] = [12, 12];
const MANY: usize = 32;

/// What is known of the endless faces of a body.
#[derive(Debug, Default)]
pub(super) struct Regions {
    /// Faces that are the wrong part of their surface.
    pub turned: BTreeSet<FaceIx>,
    /// Those of them that a seam or the end of a tube tells, and not only a fold, which a knife edge is too.
    pub proven: BTreeSet<FaceIx>,
    /// Faces of which the shape does not say which part is meant.
    pub open: BTreeSet<FaceIx>,
    /// Those of them that are the larger part, or whose part cannot be told.
    pub large: BTreeSet<FaceIx>,
    /// Those of them that are as good as half: turned they would be the other half.
    pub half: BTreeSet<FaceIx>,
}

/// Whether both parts of the surface of `face` that a bound makes are finite.
fn is_endless(body: &Body, face: FaceIx) -> bool {
    let Some(f) = body.face(face) else { return false };
    match (f.surface().as_analytic(), f.surface().as_nurbs()) {
        (Some(a), _) => matches!(a, AnalyticSurface::Sphere(_) | AnalyticSurface::Torus(_)),
        (_, Some(n)) => n.periodic_u() || n.periodic_v(),
        _ => false,
    }
}

/// The parameters of the edge of `c` on its face at the edge parameter `t`, and the step to a nearby place.
fn on_face(pcurves: &Pcurves, c: CoedgeIx, range: [f64; 2], t: f64) -> Option<([f64; 2], [f64; 2])> {
    let (uv, ts) = match pcurves.curves.get(c.index())? {
        Ok(TrimCurve::Derived { uv, t, .. }) => (uv, t),
        Ok(TrimCurve::Imported(p)) => {
            let [t0, t1] = range;
            let h = (t1 - t0) * 1e-4;
            let at = |t: f64| match (p.as_line(), p.as_nurbs()) {
                (Some((o, d)), _) => Some([o[0] + t * d[0], o[1] + t * d[1]]),
                (_, Some(n)) => n.eval(t, 0).ok().map(|d| [d.p[0], d.p[1]]),
                _ => None,
            };
            let (a, b) = (at((t - h).max(t0))?, at((t + h).min(t1))?);
            return Some((at(t)?, [b[0] - a[0], b[1] - a[1]]));
        }
        Err(_) => return None,
    };
    uv.windows(2).zip(ts.windows(2)).find_map(|(p, s)| {
        let ([a, b], [ta, tb]) = (p, s) else { return None };
        if ta == tb || !((*ta <= t && t <= *tb) || (*tb <= t && t <= *ta)) {
            return None;
        }
        let part = (t - ta) / (tb - ta);
        let step = [b[0] - a[0], b[1] - a[1]];
        Some(([a[0] + part * step[0], a[1] + part * step[1]], step))
    })
}

/// Whether the face goes on beside its own seam `c`; `None` when that is not known.
fn beside_seam(body: &Body, pcurves: &Pcurves, index: &TrimIndex, c: CoedgeIx) -> Option<bool> {
    let [t0, t1] = body.edge(body.coedge(c)?.edge())?.param_range();
    let chart = index.chart();
    let (mut inside, mut outside) = (0usize, 0usize);
    for part in PLACES {
        let Some((uv, step)) = on_face(pcurves, c, [t0, t1], t0 + (t1 - t0) * part) else { continue };
        // Across the seam: the periodic direction in which it runs less.
        let run = |k: usize, p: Option<f64>| p.map(|p| (step[k].abs() / p, k, p));
        let across = [run(0, chart.period_u), run(1, chart.period_v)].into_iter().flatten();
        let (_, k, p) = across.min_by(|a, b| a.0.total_cmp(&b.0))?;
        for side in [-BESIDE * p, BESIDE * p] {
            let mut q = uv;
            if let Some(x) = q.get_mut(k) {
                *x += side;
            }
            match classify_uv(index, q[0], q[1], DEFAULT_TOL_M) {
                Ok(TrimClass::Inside) => inside += 1,
                Ok(TrimClass::Outside) => outside += 1,
                _ => {}
            }
        }
    }
    match (inside, outside) {
        (0, 0) => None,
        (_, 0) => Some(true),
        (0, _) => Some(false),
        _ => None,
    }
}

/// What the ends of a spline surface that is closed in one direction say about a face on it: whether it is
/// the part that is meant.
///
/// `off` is how far edges lie from their faces, in metres: a bound along an end can run beside it by so much.
fn at_ends(body: &Body, index: &TrimIndex, face: FaceIx, off: f64) -> Option<bool> {
    let n = body.face(face)?.surface().as_nurbs()?;
    // The parameter that runs along the tube.
    let k = match [index.chart().period_u, index.chart().period_v] {
        [Some(_), None] => 1,
        [None, Some(_)] => 0,
        _ => return None,
    };
    let (u, v) = n.domain();
    let domain = [u, v];
    let (lo, hi) = *domain.get(k)?;
    let (first, last) = *domain.get(1 - k)?;
    let at = |along: f64, part: f64| {
        let round = first + (last - first) * part;
        if k == 1 {
            [round, along]
        } else {
            [along, round]
        }
    };
    let mut reach = (hi - lo) * BESIDE;
    if off > DEFAULT_TOL_M {
        let mut long = 0.0;
        let mut last: Option<[f64; 3]> = None;
        for i in 0..=GRID[1] {
            let q = at(lo + (hi - lo) * i as f64 / GRID[1] as f64, 0.1);
            let p = n.eval(q[0], q[1], 0).ok()?.p;
            long += last.map_or(0.0, |l| super::edge::dist(p, l));
            last = Some(p);
        }
        let part = 3.0 * off / long;
        if part.is_nan() || part > NEAR_END {
            return None;
        }
        reach = reach.max((hi - lo) * part);
    }
    let mut answer = None;
    for (end, near) in [(lo, lo + reach), (hi, hi - reach)] {
        let there = |x: f64| (x - end).abs() < reach * 0.5;
        let bound =
            index.segments().iter().any(|g| !g.seam && [g.a, g.b].iter().all(|p| p.get(k).is_some_and(|x| there(*x))));
        let point = {
            let p = [0.1, 0.4, 0.7].map(|part| at(end, part)).map(|q| n.eval(q[0], q[1], 0).ok().map(|d| d.p));
            let [Some(a), Some(b), Some(c)] = p else { return None };
            [b, c].iter().all(|x| {
                let d = [x[0] - a[0], x[1] - a[1], x[2] - a[2]];
                dot(d, d) < 1e-18
            })
        };
        let seen: Vec<_> = [0.13, 0.37, 0.61, 0.89]
            .map(|part| at(near, part))
            .iter()
            .filter_map(|q| classify_uv(index, q[0], q[1], DEFAULT_TOL_M).ok())
            .collect();
        let all = |class: TrimClass| !seen.is_empty() && seen.iter().all(|c| *c == class);
        match (bound, point) {
            // Nothing lies beyond a bound along the end, so the face is on this side of it.
            (true, _) if all(TrimClass::Inside) => answer = answer.or(Some(true)),
            (true, _) if all(TrimClass::Outside) => return Some(false),
            (false, false) if all(TrimClass::Inside) => return Some(false),
            (false, false) if all(TrimClass::Outside) => answer = answer.or(Some(true)),
            _ => {}
        }
    }
    answer
}

/// The unit direction in which the face of `c` goes away from the edge at the parameter `t`.
fn away(body: &Body, pcurves: &Pcurves, c: CoedgeIx, t: f64) -> Option<[f64; 3]> {
    let coedge = body.coedge(c)?;
    let face = body.face(body.r#loop(coedge.r#loop())?.face())?;
    let along = tangent(body.edge(coedge.edge())?.curve()?, t)?;
    let ([u, v], _) = on_face(pcurves, c, body.edge(coedge.edge())?.param_range(), t)?;
    let at = match (face.surface().as_analytic(), face.surface().as_nurbs()) {
        (Some(a), _) => a.eval(u, v, 1).ok()?,
        (_, Some(n)) => n.eval(u, v, 1).ok()?,
        _ => return None,
    };
    let left = cross(at.normal().ok()??, along);
    // The material is left of the walk along the bound, seen from outside.
    let back = (coedge.sense() == Sense::Reversed) != (face.sense() == Sense::Reversed);
    let size = fid_num::f::sqrt(dot(left, left)).ok().filter(|x| *x > 0.0)?;
    Some(left.map(|x| if back { -x / size } else { x / size }))
}

fn tangent(curve: &CurveDef, t: f64) -> Option<[f64; 3]> {
    match (curve.as_analytic(), curve.as_nurbs()) {
        (Some(a), _) => a.eval(t, 1).ok()?.d1,
        (_, Some(n)) => n.eval(t, 1).ok()?.d1,
        _ => None,
    }
}

/// `Some(true)` when the faces at an edge lie on the same side of it all along, `Some(false)` when they go
/// on smoothly.
fn folds(body: &Body, pcurves: &Pcurves, edge: EdgeIx, [a, b]: [CoedgeIx; 2]) -> Option<bool> {
    let [t0, t1] = body.edge(edge)?.param_range();
    let mut all: Option<bool> = None;
    for part in PLACES {
        let t = t0 + (t1 - t0) * part;
        let c = dot(away(body, pcurves, a, t)?, away(body, pcurves, b, t)?);
        let now = match c {
            c if c > ALONG => true,
            c if c < -ALONG => false,
            _ => return None,
        };
        if all.is_some_and(|x| x != now) {
            return None;
        }
        all = Some(now);
    }
    all
}

/// How large a part of its surface a face is, told by a grid of points; `None` when it cannot be told.
fn part_of(body: &Body, index: &TrimIndex, face: FaceIx) -> Option<f64> {
    let surface = body.face(face)?.surface();
    let ((u0, u1), (v0, v1)) = match (surface.as_analytic(), surface.as_nurbs()) {
        (Some(AnalyticSurface::Sphere(_)), _) => {
            let [turn, quarter] = [std::f64::consts::TAU, std::f64::consts::FRAC_PI_2];
            ((0.0, turn), (-quarter, quarter))
        }
        (Some(_), _) => ((0.0, std::f64::consts::TAU), (0.0, std::f64::consts::TAU)),
        (_, Some(n)) => n.domain(),
        _ => return None,
    };
    let (mut mine, mut whole) = (0.0, 0.0);
    let [across, up] = GRID;
    for i in 0..across {
        for j in 0..up {
            let u = u0 + (u1 - u0) * (i as f64 + 0.47) / across as f64;
            let v = v0 + (v1 - v0) * (j as f64 + 0.53) / up as f64;
            let at = match (surface.as_analytic(), surface.as_nurbs()) {
                (Some(a), _) => a.eval(u, v, 1).ok()?,
                (_, Some(n)) => n.eval(u, v, 1).ok()?,
                _ => return None,
            };
            let n = cross(at.su?, at.sv?);
            let area = fid_num::f::sqrt(dot(n, n)).ok()?;
            match classify_uv(index, u, v, DEFAULT_TOL_M) {
                Ok(TrimClass::Inside) => mine += area,
                Ok(_) => {}
                Err(_) => return None,
            }
            whole += area;
        }
    }
    Some(mine / whole).filter(|x| x.is_finite())
}

/// Whether two surfaces without an end are the same, up to the digits of a file.
fn same_surface(a: &AnalyticSurface, b: &AnalyticSurface) -> bool {
    let near = |a: [f64; 3], b: [f64; 3], by: f64| {
        let d = sub(a, b);
        dot(d, d) <= by * by
    };
    match (a, b) {
        (AnalyticSurface::Sphere(a), AnalyticSurface::Sphere(b)) => {
            near(a.placement().origin(), b.placement().origin(), SAME_M) && (a.radius() - b.radius()).abs() <= SAME_M
        }
        (AnalyticSurface::Torus(a), AnalyticSurface::Torus(b)) => {
            let ((r, t), (s, w)) = (a.radii(), b.radii());
            let (x, y) = (a.placement().axis(), b.placement().axis());
            near(a.placement().origin(), b.placement().origin(), SAME_M)
                && (near(x, y, 1e-6) || near(x, y.map(|c| -c), 1e-6))
                && (r - s).abs() <= SAME_M
                && (t - w).abs() <= SAME_M
        }
        _ => false,
    }
}

/// The faces on balls and rings that share a part of their surface with another face, wide enough that it is
/// no edge that lies a little aside.
fn overlapping(body: &Body, indexes: &BTreeMap<FaceIx, &TrimIndex>) -> BTreeSet<FaceIx> {
    let mut groups: BTreeMap<[i64; 5], Vec<(FaceIx, &TrimIndex, &AnalyticSurface)>> = BTreeMap::new();
    for (&f, &index) in indexes {
        let Some(s) = body.face(f).and_then(|x| x.surface().as_analytic()) else { continue };
        let (o, [r, t]) = match s {
            AnalyticSurface::Sphere(b) => (b.placement().origin(), [b.radius(), -1.0]),
            AnalyticSurface::Torus(b) => (b.placement().origin(), [b.radii().0, b.radii().1]),
            _ => continue,
        };
        let key = [o[0], o[1], o[2], r, t].map(|x| (x / CELL_M).round() as i64);
        groups.entry(key).or_default().push((f, index, s));
    }
    let mut out = BTreeSet::new();
    for group in groups.values() {
        let Some(&(_, _, s)) = group.first() else { continue };
        let all: Vec<_> = group.iter().filter(|g| same_surface(s, g.2)).collect();
        if all.len() < 2 {
            continue;
        }
        let (tau, right) = (std::f64::consts::TAU, std::f64::consts::FRAC_PI_2);
        let whole = match s {
            AnalyticSurface::Sphere(_) => [[0.0, tau], [-right, right]],
            _ => [[0.0, tau], [0.0, tau]],
        };
        // Points all over the surface, and more on each face where there are not too many of them.
        let mut points = grid(s, whole, GRID);
        for (_, index, own) in all.iter().filter(|_| all.len() <= MANY) {
            let mut part = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
            for g in index.segments() {
                for (k, r) in part.iter_mut().enumerate() {
                    *r = [r[0].min(g.bbox[0][k]), r[1].max(g.bbox[1][k])];
                }
            }
            if part.iter().flatten().all(|x| x.is_finite()) {
                points.extend(grid(own, part, OWN));
            }
        }
        for p in points {
            let inside = |(_, index, own): &(FaceIx, &TrimIndex, &AnalyticSurface), near: f64| {
                own.invert(p).is_ok_and(|f| matches!(classify_uv(index, f.u, f.v, near), Ok(TrimClass::Inside)))
            };
            let here: Vec<_> = all.iter().filter(|g| inside(g, DEFAULT_TOL_M)).collect();
            if here.len() < 2 {
                continue;
            }
            let deep: Vec<FaceIx> = here.into_iter().filter(|g| inside(g, DEEP_M)).map(|g| g.0).collect();
            if deep.len() > 1 {
                out.extend(deep);
            }
        }
    }
    out
}

/// Points of a surface in the middle of the fields of a grid over a part of its parameters.
fn grid(s: &AnalyticSurface, part: [[f64; 2]; 2], [across, up]: [usize; 2]) -> Vec<[f64; 3]> {
    let at = |r: [f64; 2], i: usize, n: usize, off: f64| r[0] + (r[1] - r[0]) * (i as f64 + off) / n as f64;
    let all = (0..across * up).map(|k| [at(part[0], k % across, across, 0.47), at(part[1], k / across, up, 0.53)]);
    all.filter_map(|[u, v]| s.eval(u, v, 0).ok().map(|d| d.p)).collect()
}

/// Looks at every endless face of `body`. `indexes` has the trimming of the faces that can be decided, and
/// `known` the faces that are turned for another reason: nothing is concluded from an edge with one of them.
/// `off` is how far the edges lie from their faces at most, in metres.
pub(super) fn regions(
    body: &Body,
    pcurves: &Pcurves,
    indexes: &BTreeMap<FaceIx, &TrimIndex>,
    known: &BTreeSet<FaceIx>,
    off: f64,
) -> Regions {
    let mut out = Regions::default();
    let asked = |f: FaceIx| is_endless(body, f) && !known.contains(&f) && indexes.contains_key(&f);
    // What the seams and the smooth edges say of each face, and with which other faces it folds.
    let mut sound: BTreeSet<FaceIx> = BTreeSet::new();
    let mut fold: BTreeMap<FaceIx, BTreeSet<FaceIx>> = BTreeMap::new();
    let mut uses: BTreeMap<EdgeIx, Vec<(CoedgeIx, FaceIx)>> = BTreeMap::new();
    for l in body.loops() {
        for &c in l.coedges() {
            if let Some(coedge) = body.coedge(c) {
                uses.entry(coedge.edge()).or_default().push((c, l.face()));
            }
        }
    }
    for (&edge, list) in &uses {
        let [(a, f), (b, g)] = list[..] else { continue };
        if f == g {
            let Some(index) = indexes.get(&f).filter(|_| asked(f)) else { continue };
            match beside_seam(body, pcurves, index, a) {
                Some(true) => {
                    sound.insert(f);
                }
                Some(false) => {
                    out.turned.insert(f);
                }
                None => {}
            }
        } else if (asked(f) || asked(g)) && !known.contains(&f) && !known.contains(&g) {
            match folds(body, pcurves, edge, [a, b]) {
                Some(true) => {
                    fold.entry(f).or_default().insert(g);
                    fold.entry(g).or_default().insert(f);
                }
                Some(false) => sound.extend([f, g]),
                None => {}
            }
        }
    }
    for (&f, index) in indexes.iter().filter(|(f, _)| asked(**f)) {
        match at_ends(body, index, f, off) {
            Some(true) => {
                sound.insert(f);
            }
            Some(false) => {
                out.turned.insert(f);
            }
            None => {}
        }
    }
    out.proven = out.turned.clone();
    out.turned.extend(overlapping(body, indexes));
    for (&f, with) in fold.iter().filter(|(f, _)| asked(**f)) {
        // Of two endless faces that fold, the one that goes on smoothly elsewhere is right.
        let doubted = |g: &FaceIx| !asked(*g) || sound.contains(g);
        if !sound.contains(&f) || !with.iter().all(doubted) {
            out.turned.insert(f);
        }
    }
    for (&f, index) in indexes.iter().filter(|(f, _)| asked(**f) && !sound.contains(f)) {
        let bare = body.face(f).is_none_or(|x| x.loops().is_empty());
        if bare || out.turned.contains(&f) {
            continue;
        }
        out.open.insert(f);
        match part_of(body, index, f) {
            Some(x) if x < 0.5 - HALF => {}
            Some(x) if x <= 0.5 + HALF => {
                out.half.insert(f);
            }
            _ => {
                out.large.insert(f);
            }
        }
    }
    out
}
