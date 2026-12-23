//! The extent of a body along the axes, from its exact curves and surfaces.
//!
//! The largest and smallest coordinate of a face lie on its boundary, at the apex of a cone, or
//! where the surface is square to the axis. On analytic curves and surfaces these places have a
//! closed form. On B-splines they are found by a grid and then by Newton steps, so a bulge
//! narrower than the grid can be missed: the result is a statement for people, not a bound.

use core::f64::consts::{FRAC_PI_2, PI, TAU};
use std::collections::BTreeMap;

use fid_geo_cad::{inside_uv, Body, CurveDef, CurveParams, EdgeIx, EntityIx, FaceIx, Pcurves, SurfaceDef, TrimIndex};
use fid_geo_nurbs::{AnalyticSurface, Curve, NurbsCurve, NurbsSurface, Surface};

/// Samples per knot span of a curve and per direction of a surface.
const CURVE_SAMPLES: usize = 8;
const GRID: usize = 24;
/// Newton steps from the best sample.
const STEPS: usize = 12;

struct Extent {
    lo: [f64; 3],
    hi: [f64; 3],
}

impl Extent {
    /// Whether `p` lies outside of the box.
    fn grows(&self, p: [f64; 3]) -> bool {
        (0..3).any(|k| p[k] < self.lo[k] || p[k] > self.hi[k])
    }

    fn add(&mut self, p: [f64; 3]) {
        for k in 0..3 {
            if p[k] < self.lo[k] {
                self.lo[k] = p[k];
            }
            if p[k] > self.hi[k] {
                self.hi[k] = p[k];
            }
        }
    }
}

/// `(min, max)` in metres. `None` when nothing could be evaluated, or when a face whose boundary is not
/// known could reach further than all that is known.
pub fn extent(body: &Body, pcurves: &Pcurves) -> Option<Corners> {
    let (known, at_most) = reach(body, &indexes(body, pcurves))?;
    (known == at_most).then_some(known)
}

/// The trimming of the faces of a body.
pub(super) type Indexes = BTreeMap<FaceIx, TrimIndex>;

pub(super) fn indexes(body: &Body, pcurves: &Pcurves) -> Indexes {
    let ix = body.faces().iter().filter_map(|f| match body.lookup(f.id()) {
        Some(EntityIx::Face(ix)) => Some(ix),
        _ => None,
    });
    ix.filter_map(|ix| Some((ix, TrimIndex::build(body, pcurves, ix).ok()?))).collect()
}

/// The smallest and the largest coordinates.
pub type Corners = ([f64; 3], [f64; 3]);

/// The box around what is known of a body, and the one around all that could belong to it.
///
/// `indexes` has the trimming of the faces; one that is not there counts as not known.
pub(super) fn reach(body: &Body, indexes: &Indexes) -> Option<(Corners, Corners)> {
    let mut out = Extent { lo: [f64::INFINITY; 3], hi: [f64::NEG_INFINITY; 3] };
    for v in body.vertices() {
        out.add(v.point());
    }
    for e in body.edges() {
        if let Some(c) = e.curve() {
            edge(c, e.param_range(), &mut out);
        }
    }
    let round =
        |s: &SurfaceDef| !matches!(s.as_analytic(), Some(AnalyticSurface::Plane(_) | AnalyticSurface::Cylinder(_)));
    let mut unknown = Vec::new();
    // Places of which it cannot be told whether they belong to their face.
    let mut doubt = Vec::new();
    for f in body.faces().iter().filter(|f| round(f.surface())) {
        let Some(EntityIx::Face(ix)) = body.lookup(f.id()) else { continue };
        let index = indexes.get(&ix).filter(|i| i.undecidable().is_none());
        if index.is_none() && !whole(body, ix) {
            unknown.push(f.surface());
        } else {
            face(index, f.surface(), &mut out, &mut doubt);
        }
    }
    let known = (out.lo, out.hi);
    // The whole surface is never smaller than the face on it.
    unknown.into_iter().for_each(|s| face(None, s, &mut out, &mut doubt));
    doubt.into_iter().for_each(|p| out.add(p));
    let ok = out.lo.iter().chain(&out.hi).all(|x| x.is_finite());
    ok.then_some((known, (out.lo, out.hi)))
}

/// Whether every edge of a face is a seam: used twice by it, so that no other face goes on there.
fn whole(body: &Body, face: FaceIx) -> bool {
    let mut uses: BTreeMap<EdgeIx, u32> = BTreeMap::new();
    let loops = body.face(face).into_iter().flat_map(|f| f.loops()).filter_map(|&l| body.r#loop(l));
    for c in loops.flat_map(|l| l.coedges()).filter_map(|&c| body.coedge(c)) {
        *uses.entry(c.edge()).or_default() += 1;
    }
    uses.values().all(|&n| n == 2)
}

fn atan2(y: f64, x: f64) -> f64 {
    fid_num::f::atan2(y, x).unwrap_or(0.0)
}

fn edge(c: &CurveDef, [t0, t1]: [f64; 2], out: &mut Extent) {
    if let Some(a) = c.as_analytic() {
        let mut at = |t: f64| {
            if let Ok(d) = a.eval(t, 0) {
                out.add(d.p);
            }
        };
        at(t0);
        at(t1);
        let (frame, a1, a2) = match c.params() {
            Some(CurveParams::Circle { frame, radius }) => (frame, *radius, *radius),
            Some(CurveParams::Ellipse { frame, semi_axis_1, semi_axis_2 }) => (frame, *semi_axis_1, *semi_axis_2),
            _ => return,
        };
        let y = crate::geom::place::cross(frame.axis, frame.ref_dir);
        for k in 0..3 {
            let t = atan2(a2 * y[k], a1 * frame.ref_dir[k]);
            for s in [t, t + PI] {
                let s = s + ((t0 - s) / TAU).ceil() * TAU;
                if s <= t1 {
                    at(s);
                }
            }
        }
        return;
    }
    if let Some(n) = c.as_nurbs() {
        spline(n, t0, t1, out);
    }
}

fn spline(n: &NurbsCurve, t0: f64, t1: f64, out: &mut Extent) {
    let mut at = vec![t0];
    let knots = n.knots().as_slice();
    at.extend(knots.iter().copied().filter(|&k| k > t0 && k < t1));
    at.dedup();
    at.push(t1);
    let mut seen: Vec<(f64, [f64; 3])> = Vec::with_capacity(CURVE_SAMPLES * at.len());
    for w in at.windows(2) {
        let [a, b] = [w[0], w[1]];
        for i in 0..=CURVE_SAMPLES {
            let t = if i == CURVE_SAMPLES { b } else { a + (b - a) * i as f64 / CURVE_SAMPLES as f64 };
            let Ok(d) = n.eval(t, 0) else { continue };
            out.add(d.p);
            seen.push((t, d.p));
        }
    }
    // From every sample that no neighbour passes, and that could reach further than what is known: with an
    // extreme just before the end of a closed curve the best sample is its beginning.
    for k in 0..3 {
        for up in [false, true] {
            let high = |p: [f64; 3]| if up { p[k] } else { -p[k] };
            let slack = seen.windows(2).map(|w| (w[0].1[k] - w[1].1[k]).abs()).fold(0.0f64, f64::max);
            for (i, &(start, p)) in seen.iter().enumerate() {
                let known = if up { out.hi[k] } else { -out.lo[k] };
                let beside = [i.checked_sub(1), Some(i + 1)].into_iter().flatten().filter_map(|j| seen.get(j));
                if high(p) + slack < known || beside.into_iter().any(|q| high(q.1) > high(p)) {
                    continue;
                }
                let mut t = start;
                for _ in 0..STEPS {
                    let Ok(d) = n.eval(t, 2) else { break };
                    out.add(d.p);
                    let (Some(d1), Some(d2)) = (d.d1, d.d2) else { break };
                    if d2[k] == 0.0 {
                        break;
                    }
                    let next = (t - d1[k] / d2[k]).clamp(t0, t1);
                    if next == t || !next.is_finite() {
                        break;
                    }
                    t = next;
                }
            }
        }
    }
}

/// The places of a face at which it can reach further than its boundary; of the whole surface without
/// an index.
fn face(index: Option<&TrimIndex>, s: &SurfaceDef, out: &mut Extent, doubt: &mut Vec<[f64; 3]>) {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for g in index.iter().flat_map(|i| i.segments()) {
        for k in 0..2 {
            lo[k] = lo[k].min(g.bbox[0][k]);
            hi[k] = hi[k].max(g.bbox[1][k]);
        }
    }
    let inside = |u: f64, v: f64| match index {
        Some(i) => inside_uv(i, u, v).ok(),
        None => Some(true),
    };
    if let Some(a) = s.as_analytic() {
        let mut at = |u: f64, v: f64| {
            if let Some(d) = a.eval(u, v, 0).ok().filter(|d| out.grows(d.p)) {
                match inside(u, v) {
                    Some(true) => out.add(d.p),
                    Some(false) => {}
                    None => doubt.push(d.p),
                }
            }
        };
        match a {
            AnalyticSurface::Sphere(b) => {
                let pl = b.placement();
                for k in 0..3 {
                    let (x, y, z) = (pl.ref_dir()[k], pl.y_dir()[k], pl.axis()[k]);
                    let v = fid_num::f::asin(z.clamp(-1.0, 1.0)).unwrap_or(FRAC_PI_2);
                    let u = turn(atan2(y, x));
                    at(u, v);
                    at(turn(u + PI), -v);
                }
            }
            AnalyticSurface::Torus(b) => {
                let pl = b.placement();
                for k in 0..3 {
                    let (x, y, z) = (pl.ref_dir()[k], pl.y_dir()[k], pl.axis()[k]);
                    let across = fid_num::f::hypot(x, y).unwrap_or(0.0);
                    let u = turn(atan2(y, x));
                    for (u, c) in [(u, across), (turn(u + PI), -across)] {
                        let v = turn(atan2(z, c));
                        at(u, v);
                        at(u, turn(v + PI));
                    }
                }
            }
            AnalyticSurface::Cone(c) => {
                if let Ok(t) = fid_num::f::tan(c.half_angle()) {
                    at(0.0, -c.radius() / t);
                }
            }
            _ => {}
        }
        return;
    }
    if let Some(n) = s.as_nurbs() {
        let ((u0, u1), (v0, v1)) = n.domain();
        let all = n.periodic_u() || n.periodic_v() || !lo[0].is_finite();
        let range =
            if all { [(u0, u1), (v0, v1)] } else { [(lo[0].max(u0), hi[0].min(u1)), (lo[1].max(v0), hi[1].min(v1))] };
        patch(n, range, &inside, out, doubt);
    }
}

fn turn(t: f64) -> f64 {
    let t = t - (t / TAU).floor() * TAU;
    if t >= TAU {
        0.0
    } else {
        t
    }
}

fn patch(
    n: &NurbsSurface,
    r: [(f64, f64); 2],
    inside: &dyn Fn(f64, f64) -> Option<bool>,
    out: &mut Extent,
    doubt: &mut Vec<[f64; 3]>,
) {
    let at = |k: usize, i: usize| r[k].0 + (r[k].1 - r[k].0) * (i as f64 + 0.5) / GRID as f64;
    let mut seen: Vec<([usize; 2], [f64; 3])> = Vec::with_capacity(GRID * GRID);
    for i in 0..GRID {
        for j in 0..GRID {
            if let Ok(d) = n.eval(at(0, i), at(1, j), 0) {
                seen.push(([i, j], d.p));
            }
        }
    }
    // Whether a place belongs to the face is a dear question, so it is asked once, and only where the answer
    // can matter: at a place that reaches further than what is known, or whose neighbours could.
    let mut asked: BTreeMap<[usize; 2], Option<bool>> = BTreeMap::new();
    for k in 0..3 {
        for up in [false, true] {
            let high = |x: f64| if up { x } else { -x };
            let step = seen.windows(2).filter(|w| w[0].0[0] == w[1].0[0]).map(|w| (w[0].1[k] - w[1].1[k]).abs());
            let mut slack = step.fold(0.0f64, f64::max);
            let rows = seen.iter().zip(seen.iter().skip(GRID)).filter(|(a, b)| a.0[1] == b.0[1]);
            slack = rows.map(|(a, b)| (a.1[k] - b.1[k]).abs()).fold(slack, f64::max);
            let mut order: Vec<&([usize; 2], [f64; 3])> = seen.iter().collect();
            order.sort_by(|a, b| high(b.1[k]).total_cmp(&high(a.1[k])));
            for (place, p) in order {
                let known = if up { out.hi[k] } else { -out.lo[k] };
                if high(p[k]) + slack <= known {
                    break;
                }
                let start = [at(0, place[0]), at(1, place[1])];
                match *asked.entry(*place).or_insert_with(|| inside(start[0], start[1])) {
                    Some(true) => {
                        out.add(*p);
                        climb(n, r, start, k, inside, out, doubt);
                        break;
                    }
                    Some(false) => {}
                    None => doubt.push(*p),
                }
            }
        }
    }
}

/// Goes from `start` to the place where the surface is square to the axis `k`, by Newton steps.
fn climb(
    n: &NurbsSurface,
    r: [(f64, f64); 2],
    start: [f64; 2],
    k: usize,
    inside: &dyn Fn(f64, f64) -> Option<bool>,
    out: &mut Extent,
    doubt: &mut Vec<[f64; 3]>,
) {
    let [mut u, mut v] = start;
    for _ in 0..STEPS {
        let Ok(d) = n.eval(u, v, 2) else { break };
        if out.grows(d.p) {
            match inside(u, v) {
                Some(true) => out.add(d.p),
                Some(false) => {}
                None => doubt.push(d.p),
            }
        }
        let (Some(su), Some(sv), Some(a), Some(b), Some(c)) = (d.su, d.sv, d.suu, d.suv, d.svv) else { break };
        let det = a[k] * c[k] - b[k] * b[k];
        if det == 0.0 {
            break;
        }
        let du = (b[k] * sv[k] - c[k] * su[k]) / det;
        let dv = (b[k] * su[k] - a[k] * sv[k]) / det;
        let next = [(u + du).clamp(r[0].0, r[0].1), (v + dv).clamp(r[1].0, r[1].1)];
        if next == [u, v] || !next.iter().all(|x| x.is_finite()) {
            break;
        }
        [u, v] = next;
    }
}
