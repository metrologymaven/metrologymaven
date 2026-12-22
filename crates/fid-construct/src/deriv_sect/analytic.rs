//! Exact plane sections of trimmed planes and cylinders (spec node `KRN.CONS.DERIV.SECT.ANALYTIC`).
//! Cones, tori and spheres are not built yet and are refused.
//!
//! # The curve
//!
//! A plane meets the cutting plane in a line. A cylinder meets it in two lines along its axis, when the
//! axis lies in the cutting plane's direction, or in an ellipse, which is a function `v(u)` of the
//! azimuth. Nothing is tessellated.
//!
//! # The trim
//!
//! The curve is split where the edges of the face pass through the cutting plane. Those points are found
//! on the edge curves, not on the face, so two faces that share an edge get the same point bit for bit.
//! Edges that the face uses twice (seams) split nothing. A piece is kept when `classify_uv` puts a point
//! inside it on the face, and pieces that touch are joined again.
//!
//! # Sampling
//!
//! The distance of an arc of an ellipse from its chord is largest at the middle of its azimuth, because
//! an ellipse is an affine image of a circle. An arc is halved until that distance is within the chord
//! tolerance.
use super::*;
use crate::contract::ConstructError;
use core::f64::consts::{FRAC_PI_4, PI, TAU};
use fid_fit::contract::{unit_direction, V3};
use fid_geo_cad::{classify_uv, Body, CurveDef, Edge, EdgeIx, FaceIx, Pcurves, TrimClass, TrimIndex, DEFAULT_TOL_M};
use fid_geo_nurbs::{AnalyticCurve, AnalyticSurface, Curve as _, Placement, Surface as _};
use fid_num::{f, red};
use std::collections::BTreeMap;

const OP: &str = "deriv_sect.analytic";
/// An end of an edge this close to the cutting plane lies on it, in metres.
const VERTEX_TOL_M: f64 = 1e-10;
/// Crossings closer than this are one, in metres.
const SAME_POINT_M: f64 = 1e-9;
/// A cylinder axis this parallel to the cutting plane is parallel: over 10 m it leaves the plane by
/// 1e-11 m.
const PARALLEL: f64 = 1e-12;
/// Intervals per knot span of a spline edge that are searched for a crossing.
const PER_SPAN: usize = 8;

fn unsupported() -> ConstructError {
    ConstructError::InvalidFeature { index: Some(0), code: "surface_not_supported" }
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
/// `p + s d`.
fn along(p: V3, s: f64, d: V3) -> V3 {
    [p[0] + s * d[0], p[1] + s * d[1], p[2] + s * d[2]]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn length(v: V3) -> Result<f64, ConstructError> {
    Ok(f::sqrt(red::dot(&v, &v)?)?)
}
fn push<T>(list: &mut Vec<T>, item: T) -> Result<(), ConstructError> {
    list.try_reserve(1).map_err(|_| allocation_failed(OP))?;
    list.push(item);
    Ok(())
}

// ------------------------------------------------------------------ crossings of the edges

/// Where an edge meets the cutting plane.
#[derive(Debug, Clone, Copy)]
struct Crossing {
    edge: u32,
    t: f64,
    at: V3,
}

fn point(c: &CurveDef, t: f64) -> Result<V3, ConstructError> {
    let d = match (c.as_analytic(), c.as_nurbs()) {
        (Some(a), _) => a.eval(t, 0),
        (_, Some(n)) => n.eval(t, 0),
        _ => return Err(ConstructError::InvalidFeature { index: None, code: "edge_curve" }),
    };
    Ok(d.map_err(eval_error)?.p)
}

/// The parameters in `[t0, t1]` at which `h + a cos t + b sin t` vanishes.
fn harmonic(h: f64, a: f64, b: f64, [t0, t1]: [f64; 2]) -> Result<Vec<f64>, ConstructError> {
    let r = f::hypot(a, b)?;
    if h.abs() > r || r == 0.0 {
        return Ok(Vec::new());
    }
    let middle = f::atan2(b, a)?;
    let half = f::atan2(f::sqrt((r - h.abs()) * (r + h.abs()))?, 0.0 - h)?;
    let mut out = Vec::new();
    for t in [middle - half, middle + half] {
        let mut t = t + TAU * ((t0 - t) / TAU).ceil();
        while t <= t1 && out.len() < 8 {
            out.push(t);
            t += TAU;
        }
    }
    Ok(out)
}

/// Halves `[lo, hi]`, over which `g` changes sign, down to two neighbouring numbers.
fn bisect(mut lo: f64, mut hi: f64, g: impl Fn(f64) -> Result<f64, ConstructError>) -> Result<f64, ConstructError> {
    let below = g(lo)? < 0.0;
    for _ in 0..1100 {
        let mid = lo + 0.5 * (hi - lo);
        if mid <= lo || mid >= hi {
            break;
        }
        if (g(mid)? < 0.0) == below {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Ok(if g(lo)?.abs() <= g(hi)?.abs() { lo } else { hi })
}

/// The crossings of an edge, its ends included when they lie on the plane. An edge inside the plane
/// gives its two ends.
fn crossings(ix: EdgeIx, edge: &Edge, plane: &SectionPlane) -> Result<Vec<Crossing>, ConstructError> {
    let Some(curve) = edge.curve() else { return Ok(Vec::new()) };
    let [t0, t1] = edge.param_range();
    let height = |t: f64| plane.distance(point(curve, t)?);
    let ends = [height(t0)?, height(t1)?];
    let on = ends.map(|h| h.abs() <= VERTEX_TOL_M);
    let mut found: Vec<f64> = [t0, t1].into_iter().zip(on).filter_map(|(t, on)| on.then_some(t)).collect();
    let opposite = |a: f64, b: f64| (a < 0.0 && b > 0.0) || (a > 0.0 && b < 0.0);
    let n = plane.normal();
    match (curve.as_analytic(), curve.as_nurbs()) {
        (Some(AnalyticCurve::Line(_)), _) => {
            if on == [false; 2] && opposite(ends[0], ends[1]) {
                // From the nearer end, so that rounding is that of the shorter way.
                let s = ends[0] / (ends[0] - ends[1]);
                let t = t0 + s * (t1 - t0);
                found.push(if t < t0 { t0 } else { t });
            }
        }
        (Some(AnalyticCurve::Circle(c)), _) => {
            let p = c.placement();
            let (a, b) = (c.radius() * red::dot(&n, &p.ref_dir())?, c.radius() * red::dot(&n, &p.y_dir())?);
            found.extend(harmonic(plane.distance(p.origin())?, a, b, [t0, t1])?);
        }
        (Some(AnalyticCurve::Ellipse(c)), _) => {
            let (p, (ra, rb)) = (c.placement(), c.semi_axes());
            let (a, b) = (ra * red::dot(&n, &p.ref_dir())?, rb * red::dot(&n, &p.y_dir())?);
            found.extend(harmonic(plane.distance(p.origin())?, a, b, [t0, t1])?);
        }
        (_, Some(c)) => {
            let rate = |t: f64| -> Result<f64, ConstructError> {
                let d1 = c.eval(t, 1).map_err(eval_error)?.d1.unwrap_or([0.0; 3]);
                Ok(red::dot(&n, &d1)?)
            };
            let mut knots: Vec<f64> = c.knots().as_slice().iter().copied().filter(|k| *k > t0 && *k < t1).collect();
            knots.dedup();
            knots.insert(0, t0);
            knots.push(t1);
            let steps = PER_SPAN * (c.degree() + 1);
            for span in knots.windows(2) {
                let &[a, b] = span else { continue };
                let at = |i: usize| if i == steps { b } else { a + (b - a) * (i as f64 / steps as f64) };
                for i in 0..steps {
                    let (lo, hi) = (at(i), at(i + 1));
                    let (h0, h1) = (height(lo)?, height(hi)?);
                    if h0 == 0.0 {
                        found.push(lo);
                    } else if opposite(h0, h1) {
                        found.push(bisect(lo, hi, height)?);
                    } else if opposite(rate(lo)?, rate(hi)?) {
                        // A turn between them may reach the plane and come back.
                        let turn = bisect(lo, hi, rate)?;
                        if opposite(h0, height(turn)?) {
                            found.push(bisect(lo, turn, height)?);
                            found.push(bisect(turn, hi, height)?);
                        }
                    }
                }
            }
        }
        _ => return Err(ConstructError::InvalidFeature { index: None, code: "edge_curve" }),
    }
    let edge = u32::try_from(ix.index()).map_err(|_| limit_reached(OP, u32::MAX as usize))?;
    found.into_iter().map(|t| Ok(Crossing { edge, t, at: point(curve, t)? })).collect()
}

// ------------------------------------------------------------------ the untrimmed curve

/// The whole curve in which the surface meets the plane, by one parameter.
#[derive(Debug, Clone, Copy)]
enum Branch {
    /// `from + s dir`, in metres.
    Line { from: V3, dir: V3 },
    /// On a cylinder, by azimuth: height `h0 + h1 cos(u - turn)`.
    Ellipse { h0: f64, h1: f64, turn: f64 },
}

struct Face<'a> {
    surface: &'a AnalyticSurface,
    trim: TrimIndex,
    plane: &'a SectionPlane,
}

impl Face<'_> {
    fn at(&self, b: Branch, s: f64) -> Result<V3, ConstructError> {
        match b {
            Branch::Line { from, dir } => Ok(along(from, s, dir)),
            Branch::Ellipse { h0, h1, turn } => {
                let v = h0 + h1 * f::cos(s - turn)?;
                Ok(self.surface.eval(s, v, 0).map_err(eval_error)?.p)
            }
        }
    }
    /// The parameter of a point of the curve.
    fn parameter(&self, b: Branch, p: V3) -> Result<f64, ConstructError> {
        match b {
            Branch::Line { from, dir } => Ok(red::dot(&sub(p, from), &dir)?),
            Branch::Ellipse { .. } => Ok(self.surface.invert(p).map_err(analytic_error)?.u),
        }
    }
    fn keeps(&self, b: Branch, [s0, s1]: [f64; 2]) -> Result<bool, ConstructError> {
        // A point on the boundary says nothing unless the whole piece runs along it.
        for share in [0.5, 0.375, 0.8125] {
            let p = self.at(b, s0 + share * (s1 - s0))?;
            let foot = self.surface.invert(p).map_err(analytic_error)?;
            match classify_uv(&self.trim, foot.u, foot.v, DEFAULT_TOL_M).map_err(|e| trim_error(&e))? {
                TrimClass::Inside => return Ok(true),
                TrimClass::Outside => return Ok(false),
                TrimClass::OnBoundary => {}
            }
        }
        Ok(true)
    }
    /// The angle between the surface and the plane where the curve has parameter `s`.
    fn graze(&self, s: f64, b: Branch) -> Result<f64, ConstructError> {
        let p = self.at(b, s)?;
        let foot = self.surface.invert(p).map_err(analytic_error)?;
        let m = self.surface.normal(foot.u, foot.v).map_err(eval_error)?.unwrap_or([0.0; 3]);
        let n = self.plane.normal();
        Ok(f::atan2(length(cross(m, n))?, red::dot(&m, &n)?.abs())?)
    }
    /// Refuses a kept piece that meets the plane at too small an angle anywhere.
    fn check_graze(&self, b: Branch, [s0, s1]: [f64; 2], params: &SectionParams) -> Result<(), ConstructError> {
        let mut least = self.graze(s0 + 0.5 * (s1 - s0), b)?;
        if let Branch::Ellipse { turn, .. } = b {
            // The angle is least where the normal of the cylinder lies in the plane through its axis and
            // that of the cut: at `turn` and opposite to it.
            let mut places = vec![s0, s1];
            for k in 0..4 {
                let s = turn + PI * (((s0 - turn) / PI).ceil() + f64::from(k));
                if s <= s1 {
                    places.push(s);
                }
            }
            for s in places {
                let g = self.graze(s, b)?;
                if g < least {
                    least = g;
                }
            }
        }
        check_graze_angle(least, params.graze_angle_rad())
    }

    /// The vertices from `s0` to `s1`, both included.
    fn trace(&self, b: Branch, [s0, s1]: [f64; 2], params: &SectionParams) -> Result<Vec<V3>, ConstructError> {
        let mut out = vec![self.at(b, s0)?];
        if let Branch::Line { .. } = b {
            out.push(self.at(b, s1)?);
            return Ok(out);
        }
        let first = ((s1 - s0) / FRAC_PI_4).ceil();
        // At most a whole turn: one to nine.
        let n = if first >= 1.0 { first as u32 } else { 1 };
        for k in 0..n {
            let at = |k: u32| if k == n { s1 } else { s0 + (s1 - s0) * (f64::from(k) / f64::from(n)) };
            let mut stack = vec![(at(k), at(k + 1), 0u32)];
            while let Some((a, c, depth)) = stack.pop() {
                let (p, q) = (self.at(b, a)?, self.at(b, c)?);
                let mid = a + 0.5 * (c - a);
                let chord = sub(q, p);
                let l = length(chord)?;
                let off = sub(self.at(b, mid)?, p);
                let error = if l > 0.0 { length(cross(off, chord))? / l } else { length(off)? };
                if error <= params.chord_tol_m() {
                    push(&mut out, q)?;
                    if out.len() > MAX_SEGMENTS_PER_FACE {
                        return Err(limit_reached(OP, MAX_SEGMENTS_PER_FACE));
                    }
                } else if depth >= params.max_bisect_depth() {
                    check_chord_ratio(params.chord_tol_m(), error)?;
                } else {
                    stack.push((mid, c, depth + 1));
                    stack.push((a, mid, depth + 1));
                }
            }
        }
        Ok(out)
    }
}

/// The line in which two planes meet, near the origin of the face; `None` for parallel planes.
fn plane_line(face: &Placement, cut: &SectionPlane) -> Result<Option<Branch>, ConstructError> {
    let (o, m, n) = (face.origin(), face.axis(), cut.normal());
    let sine = length(cross(m, n))?;
    if sine <= PARALLEL {
        return Ok(None);
    }
    let dir = unit_direction(cross(m, n)).map_err(|e| fit_error(e, None))?;
    // In the face, square to the line, toward the cutting plane.
    let toward = unit_direction(cross(dir, m)).map_err(|e| fit_error(e, None))?;
    let slope = red::dot(&toward, &n)?;
    let mut from = o;
    // The second step takes off what rounding left of the first.
    for _ in 0..2 {
        from = along(from, 0.0 - cut.distance(from)? / slope, toward);
        from = along(from, 0.0 - red::dot(&sub(from, o), &m)?, m);
    }
    Ok(Some(Branch::Line { from, dir }))
}

fn cylinder_curves(pl: &Placement, r: f64, cut: &SectionPlane) -> Result<Vec<Branch>, ConstructError> {
    let n = cut.normal();
    let local = [red::dot(&n, &pl.ref_dir())?, red::dot(&n, &pl.y_dir())?, red::dot(&n, &pl.axis())?];
    // The plane is `local . x + d = 0` in the frame of the cylinder.
    let d = cut.distance(pl.origin())?;
    let across = f::hypot(local[0], local[1])?;
    let turn = f::atan2(local[1], local[0])?;
    if local[2].abs() > PARALLEL {
        return Ok(vec![Branch::Ellipse { h0: 0.0 - d / local[2], h1: 0.0 - r * across / local[2], turn }]);
    }
    if d.abs() > r {
        return Ok(Vec::new());
    }
    let half = f::sqrt((r - d.abs()) * (r + d.abs()))?;
    let (e, x, y) = ([local[0] / across, local[1] / across], pl.ref_dir(), pl.y_dir());
    let line = |side: f64| {
        let [a, b] = [0.0 - d * e[0] - side * half * e[1], side * half * e[0] - d * e[1]];
        Branch::Line { from: along(along(pl.origin(), a, x), b, y), dir: pl.axis() }
    };
    Ok(vec![line(1.0), line(-1.0)])
}

// ------------------------------------------------------------------ trimming

/// The curves in which the cutting plane meets one trimmed face, as pieces with their ends on its
/// edges. No piece when it misses the face. `uv` are the coordinates in the cutting plane.
///
/// `pcurves` are those of `body` at [`DEFAULT_TOL_M`].
///
/// # Errors
///
/// `IllConditioned` with the angle where a kept piece meets the plane too flatly, and with the ratio
/// where the chord tolerance is not reached at the greatest depth; `InvalidFeature` for a surface that
/// is not a plane or a cylinder and for a face without edges.
pub fn cut_analytic_face(
    body: &Body,
    pcurves: &Pcurves,
    face: FaceIx,
    plane: &SectionPlane,
    params: &SectionParams,
) -> Result<Vec<FaceSegment>, ConstructError> {
    let data = body.face(face).ok_or(ConstructError::InvalidParams { field: "face_filter" })?;
    let surface = data.surface().as_analytic().ok_or_else(unsupported)?;
    if !matches!(surface, AnalyticSurface::Plane(_) | AnalyticSurface::Cylinder(_)) {
        return Err(unsupported());
    }
    // The edges used once: the others are seams, inside the face.
    let mut uses: BTreeMap<EdgeIx, u32> = BTreeMap::new();
    for l in data.loops() {
        let coedges = body.r#loop(*l).map(|l| l.coedges()).unwrap_or_default();
        for c in coedges {
            let c = body.coedge(*c).ok_or(ConstructError::InvalidFeature { index: None, code: "coedge" })?;
            *uses.entry(c.edge()).or_insert(0) += 1;
        }
    }
    if uses.is_empty() {
        return Err(ConstructError::InvalidFeature { index: Some(0), code: "face_without_edges" });
    }
    let mut cuts = Vec::new();
    let mut inside = true;
    for (ix, _) in uses.iter().filter(|(_, n)| **n == 1) {
        let edge = body.edge(*ix).ok_or(ConstructError::InvalidFeature { index: None, code: "edge" })?;
        cuts.extend(crossings(*ix, edge, plane)?);
        if let (Some(c), [t0, t1]) = (edge.curve(), edge.param_range()) {
            for t in [t0, t0 + 0.5 * (t1 - t0)] {
                inside &= plane.distance(point(c, t)?)?.abs() <= VERTEX_TOL_M;
            }
        }
    }
    let branches = match surface {
        AnalyticSurface::Plane(p) => match plane_line(p.placement(), plane)? {
            Some(line) => vec![line],
            // The face lies in the cutting plane, or beside it.
            None if inside => return Err(flat(params)),
            None => Vec::new(),
        },
        AnalyticSurface::Cylinder(c) => cylinder_curves(c.placement(), c.radius(), plane)?,
        _ => return Err(unsupported()),
    };
    if branches.is_empty() {
        return Ok(Vec::new());
    }
    let trim = TrimIndex::build(body, pcurves, face).map_err(|e| trim_error(&e))?;
    let on = Face { surface, trim, plane };
    let id = u64::try_from(face.index()).map_err(|_| limit_reached(OP, usize::MAX))?;
    let mut out = Vec::new();
    for &b in &branches {
        // Of two parallel lines a point belongs to the nearer.
        let mut mine = Vec::new();
        for c in &cuts {
            if let [Branch::Line { from: a, dir }, Branch::Line { from: z, .. }] = branches[..] {
                let far = |from: V3| length(cross(sub(c.at, from), dir));
                let (to_a, to_z) = (far(a)?, far(z)?);
                let first = matches!(b, Branch::Line { from, .. } if from == a);
                if (to_a <= to_z) != first {
                    continue;
                }
            }
            push(&mut mine, (on.parameter(b, c.at)?, *c))?;
        }
        pieces(&on, id, b, mine, params, &mut out)?;
    }
    Ok(out)
}

/// The refusal of a face that lies in the cutting plane.
fn flat(params: &SectionParams) -> ConstructError {
    match check_graze_angle(0.0, params.graze_angle_rad()) {
        Err(e) => e,
        Ok(()) => ConstructError::InvalidParams { field: "thresholds.angular" },
    }
}

/// As [`cut_analytic_face`], with `PlaneMissesSurface` where there is no piece.
pub fn cut_single_analytic_face(
    body: &Body,
    pcurves: &Pcurves,
    face: FaceIx,
    plane: &SectionPlane,
    params: &SectionParams,
) -> Result<Vec<FaceSegment>, ConstructError> {
    let out = cut_analytic_face(body, pcurves, face, plane, params)?;
    if out.is_empty() {
        Err(plane_misses_surface())
    } else {
        Ok(out)
    }
}

/// Splits one curve at its crossings and adds the pieces that lie on the face.
fn pieces(
    on: &Face<'_>,
    face_id: u64,
    b: Branch,
    mut cuts: Vec<(f64, Crossing)>,
    params: &SectionParams,
    out: &mut Vec<FaceSegment>,
) -> Result<(), ConstructError> {
    let round = matches!(b, Branch::Ellipse { .. });
    cuts.sort_by(|a, c| a.0.total_cmp(&c.0).then(a.1.edge.cmp(&c.1.edge)));
    let mut marks: Vec<(f64, Crossing)> = Vec::new();
    for c in cuts {
        let same = match marks.last() {
            Some(last) => length(sub(last.1.at, c.1.at))? <= SAME_POINT_M,
            None => false,
        };
        if !same {
            push(&mut marks, c)?;
        }
    }
    if let (true, [first, .., last]) = (round, &marks[..]) {
        if length(sub(first.1.at, last.1.at))? <= SAME_POINT_M {
            marks.pop();
        }
    }
    let n = marks.len();
    // The interval after each mark, and whether the face has it.
    let count = if round { n } else { n.saturating_sub(1) };
    let mut spans = Vec::new();
    for i in 0..count {
        let (Some(a), Some(c)) = (marks.get(i), marks.get((i + 1) % n)) else { continue };
        let end = if i + 1 == n { c.0 + TAU } else { c.0 };
        let span = [a.0, end];
        push(&mut spans, (span, on.keeps(b, span)?))?;
    }
    let turn = [0.0, TAU];
    if round && spans.iter().all(|s| s.1) {
        if n == 0 && !on.keeps(b, turn)? {
            return Ok(());
        }
        on.check_graze(b, turn, params)?;
        let mut xyz = on.trace(b, turn, params)?;
        xyz.pop();
        let uv = xyz.iter().map(|p| on.plane.project_to_2d(*p)).collect::<Result<_, _>>()?;
        return push(out, FaceSegment { face_id, closed: true, uv, xyz, start: None, end: None });
    }
    // On a closed curve start after a piece that is not on the face.
    let first = if round { spans.iter().position(|s| !s.1).map_or(0, |i| i + 1) } else { 0 };
    let mut i = 0;
    while i < spans.len() {
        let at = |i: usize| (first + i) % spans.len();
        if !spans[at(i)].1 {
            i += 1;
            continue;
        }
        let from = at(i);
        let mut to = from;
        while i < spans.len() && spans[at(i)].1 {
            to = at(i);
            i += 1;
        }
        let s0 = spans[from].0[0];
        let s1 = spans[to].0[1] + if to < from { TAU } else { 0.0 };
        let (start, end) = (marks[from].1, marks[(to + 1) % n].1);
        on.check_graze(b, [s0, s1], params)?;
        let mut xyz = on.trace(b, [s0, s1], params)?;
        // The ends as the edges have them.
        if let Some(p) = xyz.first_mut() {
            *p = start.at;
        }
        if let Some(p) = xyz.last_mut() {
            *p = end.at;
        }
        let uv = xyz.iter().map(|p| on.plane.project_to_2d(*p)).collect::<Result<_, _>>()?;
        let tag = |c: Crossing| -> Result<Option<FaceEndpoint>, ConstructError> {
            let uv = on.plane.project_to_2d(c.at)?;
            Ok(Some(FaceEndpoint { edge: Some(c.edge), edge_t: Some(c.t), uv, xyz: c.at }))
        };
        push(out, FaceSegment { face_id, closed: false, uv, xyz, start: tag(start)?, end: tag(end)? })?;
    }
    Ok(())
}
