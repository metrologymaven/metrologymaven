//! The curve of an edge: resolved to a GEO definition, with the parameter range between its
//! two vertices (IO.CAD.STEP.BREP, Design: direction and range of an edge).

use core::f64::consts::TAU;

use fid_geo_cad::{CurveDef, CurveParams, Frame};
use fid_geo_nurbs::{
    invert_curve, AnalyticError, Circle, Curve, Ellipse, InvertError, Line, NurbsCurve, NurbsCurveParts, Placement,
};

use super::Cause;
use crate::geom::curve::{curve, MAX_BASIS_DEPTH};
use crate::geom::place::{axis2_3d, axpy, sub};
use crate::geom::read::{arg, arity, get, real, reference};
use crate::geom::{classify, CurveRef, Fail, Kind, Units};
use crate::P21File;

/// Two vertices of one edge closer than this are one point: the edge goes once round.
const SAME_POINT_M: f64 = 1e-9;
/// An edge whose ends are closer than this along its curve has no length.
const NO_LENGTH_M: f64 = 1e-12;

/// The geometry of an edge curve, untrimmed.
#[derive(Debug, Clone)]
pub(crate) enum Shape {
    Line(Line),
    Circle(Circle),
    Ellipse(Ellipse),
    Nurbs(NurbsCurve),
    /// `C + f (t^2 X + 2 t Y)`.
    Parabola {
        place: Placement,
        focal: f64,
    },
    /// `C + a cosh t X + b sinh t Y`.
    Hyperbola {
        place: Placement,
        a: f64,
        b: f64,
    },
}

/// A resolved edge curve; `reversed` when a trimmed curve on the way runs against its basis.
#[derive(Debug, Clone)]
pub(crate) struct EdgeShape {
    pub shape: Shape,
    pub reversed: bool,
}

/// An edge curve over its range. The edge runs from `range[0]` to `range[1]`; `swapped` when
/// that is from the second vertex to the first.
#[derive(Debug, Clone)]
pub(crate) struct Ranged {
    pub curve: CurveDef,
    pub range: [f64; 2],
    pub swapped: bool,
}

/// What came of ranging an edge.
#[derive(Debug, Clone)]
pub(crate) enum Range {
    Edge(Box<Ranged>),
    /// The two ends are one point of the curve: a pole, or an edge without length.
    NoLength,
}

pub(crate) fn frame_of(p: &Placement) -> Frame {
    Frame { origin: p.origin(), axis: p.axis(), ref_dir: p.ref_dir() }
}

pub(crate) fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    let e = sub(a, b);
    let n = fid_num::f::hypot(e[0], e[1]).and_then(|h| fid_num::f::hypot(h, e[2]));
    n.unwrap_or(f64::INFINITY)
}

fn sqrt(x: f64) -> Result<f64, Cause> {
    fid_num::f::sqrt(x).map_err(|_| Cause::EdgeRange)
}

/// Follows trimmed and surface curves from entity `n` to the curve that carries the geometry.
pub(crate) fn resolve(file: &P21File, n: u64, units: Units) -> Result<EdgeShape, Fail> {
    let mut at = n;
    let mut reversed = false;
    for _ in 0..MAX_BASIS_DEPTH {
        let inst = get(file, at)?;
        let kind = classify(inst);
        if let [(name, p)] = inst.parts.as_slice() {
            let conic = |count: usize| -> Result<Placement, Fail> {
                arity(p, count, at)?;
                Ok(axis2_3d(file, reference(arg(p, 1, at)?, at)?, units)?.placement)
            };
            let size = |i: usize| -> Result<f64, Fail> {
                let v = real(arg(p, i, at)?, at)? * units.length;
                if v > 0.0 && v.is_finite() {
                    Ok(v)
                } else {
                    Err(Fail::Malformed { at, what: "conic_size" })
                }
            };
            match name.as_str() {
                "PARABOLA" => {
                    let place = conic(3)?;
                    return Ok(EdgeShape { shape: Shape::Parabola { place, focal: size(2)? }, reversed });
                }
                "HYPERBOLA" => {
                    let place = conic(4)?;
                    return Ok(EdgeShape { shape: Shape::Hyperbola { place, a: size(2)?, b: size(3)? }, reversed });
                }
                _ => {}
            }
        }
        if matches!(kind, Kind::Unsupported) {
            return Err(Fail::Unsupported { at });
        }
        let shape = match curve(file, inst, kind, units)? {
            CurveRef::Line { line, .. } => Shape::Line(line),
            CurveRef::Circle(c) => Shape::Circle(c),
            CurveRef::Ellipse(e) => Shape::Ellipse(e),
            CurveRef::Nurbs(c) | CurveRef::Polyline(c) => Shape::Nurbs(c),
            CurveRef::Trimmed(t) => {
                at = t.basis;
                reversed ^= !t.sense;
                continue;
            }
            CurveRef::Surface { curve_3d, .. } => {
                at = curve_3d;
                continue;
            }
        };
        return Ok(EdgeShape { shape, reversed });
    }
    Err(Fail::Unsupported { at })
}

fn nurbs(c: NurbsCurve) -> Result<CurveDef, Cause> {
    CurveDef::nurbs(c).map_err(|_| Cause::GeometryInvalid)
}

fn analytic(p: CurveParams) -> Result<CurveDef, Cause> {
    CurveDef::analytic(p).map_err(|_| Cause::GeometryInvalid)
}

/// The range of `edge` from vertex point `p` to vertex point `q`. `one_vertex` when both are the
/// same vertex; `same_sense` is the flag of the `edge_curve`; points within `tol` of an end of a
/// B-spline are that end.
pub(crate) fn range(
    edge: &EdgeShape,
    p: [f64; 3],
    q: [f64; 3],
    one_vertex: bool,
    same_sense: bool,
    tol: f64,
) -> Result<Range, Cause> {
    let forward = same_sense != edge.reversed;
    let closed = one_vertex || dist(p, q) <= SAME_POINT_M;
    let (a, b) = if forward { (p, q) } else { (q, p) };
    match &edge.shape {
        Shape::Line(l) => {
            let t = |x| l.invert(x).map(|f| f.t).map_err(|_| Cause::EdgeRange);
            let def = analytic(CurveParams::Line { frame: frame_of(l.placement()) })?;
            Ok(ordered(def, t(p)?, t(q)?))
        }
        Shape::Circle(c) => {
            let def = analytic(CurveParams::Circle { frame: frame_of(c.placement()), radius: c.radius() })?;
            turn(def, a, b, closed, !forward, c.radius(), |x| c.invert(x).map(|f| f.t))
        }
        Shape::Ellipse(e) => {
            let (s1, s2) = e.semi_axes();
            let def =
                analytic(CurveParams::Ellipse { frame: frame_of(e.placement()), semi_axis_1: s1, semi_axis_2: s2 })?;
            turn(def, a, b, closed, !forward, s1.max(s2), |x| e.invert(x).map(|f| f.t))
        }
        Shape::Nurbs(c) => spline(c, a, b, closed, !forward, tol),
        Shape::Parabola { place, focal } => {
            let y = |x| place.to_local(x).map(|l| l[1]).map_err(|_| Cause::EdgeRange);
            let (t0, t1) = (y(p)? / (2.0 * focal), y(q)? / (2.0 * focal));
            let (lo, hi) = if t0 <= t1 { (t0, t1) } else { (t1, t0) };
            let at = |x: f64, y: f64| local(place, x, y);
            let ctrl = vec![
                at(focal * lo * lo, 2.0 * focal * lo),
                at(focal * lo * hi, focal * (lo + hi)),
                at(focal * hi * hi, 2.0 * focal * hi),
            ];
            conic_arc(ctrl, None, t0 > t1)
        }
        Shape::Hyperbola { place, a: sa, b: sb } => {
            let y = |x| place.to_local(x).map(|l| l[1]).map_err(|_| Cause::EdgeRange);
            let (s0, s1) = (y(p)? / sb, y(q)? / sb);
            let swapped = s0 > s1;
            let (s0, s1) = if swapped { (s1, s0) } else { (s0, s1) };
            let (c0, c1) = (sqrt(1.0 + s0 * s0)?, sqrt(1.0 + s1 * s1)?);
            // cosh of the difference of the two parameters, and of its half.
            let full = c0 * c1 - s0 * s1;
            let d = full + 1.0;
            let w = sqrt(d / 2.0)?;
            let at = |x: f64, y: f64| local(place, x, y);
            let ctrl = vec![at(sa * c0, sb * s0), at(sa * (c0 + c1) / d, sb * (s0 + s1) / d), at(sa * c1, sb * s1)];
            conic_arc(ctrl, Some(vec![1.0, w, 1.0]), swapped)
        }
    }
}

fn local(place: &Placement, x: f64, y: f64) -> [f64; 3] {
    axpy(axpy(place.origin(), x, place.ref_dir()), y, place.y_dir())
}

/// A quadratic Bezier arc over `[0, 1]`.
fn conic_arc(ctrl: Vec<[f64; 3]>, weights: Option<Vec<f64>>, swapped: bool) -> Result<Range, Cause> {
    if let [a, _, b] = ctrl.as_slice() {
        if dist(*a, *b) <= NO_LENGTH_M {
            return Ok(Range::NoLength);
        }
    }
    let c = NurbsCurve::new(NurbsCurveParts {
        degree: 2,
        knots: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
        ctrl,
        weights,
        periodic: false,
    })
    .map_err(|_| Cause::GeometryInvalid)?;
    Ok(Range::Edge(Box::new(Ranged { curve: nurbs(c)?, range: [0.0, 1.0], swapped })))
}

/// The range between two parameters of an open curve in metres; its direction comes from them.
fn ordered(curve: CurveDef, t0: f64, t1: f64) -> Range {
    if (t1 - t0).abs() <= NO_LENGTH_M {
        return Range::NoLength;
    }
    let swapped = t0 > t1;
    let range = if swapped { [t1, t0] } else { [t0, t1] };
    Range::Edge(Box::new(Ranged { curve, range, swapped }))
}

/// The range on a circle or an ellipse from `a` counterclockwise to `b`.
fn turn(
    curve: CurveDef,
    a: [f64; 3],
    b: [f64; 3],
    closed: bool,
    swapped: bool,
    size: f64,
    invert: impl Fn([f64; 3]) -> Result<f64, AnalyticError>,
) -> Result<Range, Cause> {
    let t0 = invert(a).map_err(|_| Cause::EdgeRange)?;
    let t1 = if closed {
        t0 + TAU
    } else {
        let t = invert(b).map_err(|_| Cause::EdgeRange)?;
        if t <= t0 {
            t + TAU
        } else {
            t
        }
    };
    if (t1 - t0) * size <= NO_LENGTH_M {
        return Ok(Range::NoLength);
    }
    Ok(Range::Edge(Box::new(Ranged { curve, range: [t0, t1], swapped })))
}

/// The parameter of the point of `c` closest to `x`, certified or not: a gap that is left shows
/// in the validation of the body.
fn nearest(c: &NurbsCurve, x: [f64; 3]) -> Result<f64, Cause> {
    match invert_curve(c, x) {
        Ok(i) => Ok(i.t),
        Err(InvertError::NonConvergence { best }) => Ok(best.t),
        Err(_) => Err(Cause::EdgeRange),
    }
}

fn point(c: &NurbsCurve, t: f64) -> Result<[f64; 3], Cause> {
    c.eval(t, 0).map(|d| d.p).map_err(|_| Cause::EdgeRange)
}

fn spline(c: &NurbsCurve, a: [f64; 3], b: [f64; 3], one: bool, swapped: bool, tol: f64) -> Result<Range, Cause> {
    let (d0, d1) = c.domain();
    let (c0, c1) = (point(c, d0)?, point(c, d1)?);
    let closed = dist(c0, c1) <= tol;
    let edge = |curve: NurbsCurve, range: [f64; 2], swapped: bool| -> Result<Range, Cause> {
        Ok(Range::Edge(Box::new(Ranged { curve: nurbs(curve)?, range, swapped })))
    };
    if one {
        if is_point(c) {
            return Ok(Range::NoLength);
        }
        if !closed {
            return Err(Cause::EdgeRange);
        }
        if dist(a, c0) <= tol {
            return edge(c.clone(), [d0, d1], swapped);
        }
        let t = nearest(c, a)?;
        return edge(twice(c)?, [t, t + (d1 - d0)], swapped);
    }
    // The end of the domain that a vertex lies at; on a closed curve both ends are one point.
    let end = |x: [f64; 3], first: bool| -> Result<f64, Cause> {
        let (g0, g1) = (dist(x, c0), dist(x, c1));
        if closed && (g0 <= tol || g1 <= tol) {
            return Ok(if first { d0 } else { d1 });
        }
        if g0 <= tol && g0 <= g1 {
            Ok(d0)
        } else if g1 <= tol {
            Ok(d1)
        } else {
            nearest(c, x)
        }
    };
    let (t0, t1) = (end(a, true)?, end(b, false)?);
    if t0 < t1 {
        edge(c.clone(), [t0, t1], swapped)
    } else if t0 == t1 {
        Ok(Range::NoLength)
    } else if closed {
        edge(twice(c)?, [t0, t1 + (d1 - d0)], swapped)
    } else {
        // An open curve gives the direction by itself, whatever the flag says.
        edge(c.clone(), [t1, t0], !swapped)
    }
}

/// All control points are one point.
fn is_point(c: &NurbsCurve) -> bool {
    c.ctrl().first().is_some_and(|&p| c.ctrl().iter().all(|&q| dist(p, q) <= NO_LENGTH_M))
}

/// A closed clamped curve run through twice, over `[d0, d1 + (d1 - d0)]`. Exact: the second run
/// has the control points of the first, its weights scaled so that they meet at the joint.
fn twice(c: &NurbsCurve) -> Result<NurbsCurve, Cause> {
    let p = c.clone().into_parts();
    let (d0, d1) = c.domain();
    let clamped = |k: &[f64], d: f64| k.iter().all(|&x| x == d);
    let n = p.knots.len();
    let (Some(head), Some(tail), Some(body)) =
        (p.knots.get(..=p.degree), p.knots.get(n.saturating_sub(p.degree + 1)..), p.knots.get(p.degree + 1..))
    else {
        return Err(Cause::EdgeRange);
    };
    if !clamped(head, d0) || !clamped(tail, d1) {
        return Err(Cause::EdgeRange);
    }
    let period = d1 - d0;
    let mut knots: Vec<f64> = p.knots.iter().copied().take(n - 1).collect();
    knots.extend(body.iter().map(|&k| k + period));
    let mut ctrl = p.ctrl.clone();
    ctrl.extend(p.ctrl.iter().skip(1));
    let weights = match &p.weights {
        None => None,
        Some(w) => {
            let (Some(first), Some(last)) = (w.first(), w.last()) else { return Err(Cause::EdgeRange) };
            let scale = last / first;
            Some(w.iter().copied().chain(w.iter().skip(1).map(|x| x * scale)).collect())
        }
    };
    NurbsCurve::new(NurbsCurveParts { degree: p.degree, knots, ctrl, weights, periodic: false })
        .map_err(|_| Cause::EdgeRange)
}

/// Points on the edge, its ends among them.
pub(crate) fn along(curve: &CurveDef, [t0, t1]: [f64; 2]) -> Vec<[f64; 3]> {
    const PARTS: usize = 24;
    let at = |k: usize| {
        let t = if k == PARTS { t1 } else { t0 + (t1 - t0) * k as f64 / PARTS as f64 };
        match (curve.as_analytic(), curve.as_nurbs()) {
            (Some(a), _) => a.eval(t, 0).ok().map(|d| d.p),
            (_, Some(n)) => n.eval(t, 0).ok().map(|d| d.p),
            _ => None,
        }
    };
    (0..=PARTS).filter_map(at).collect()
}

/// Points whose hull contains the edge.
pub(crate) fn hull(curve: &CurveDef, range: [f64; 2], out: &mut Vec<[f64; 3]>) {
    if let Some(c) = curve.as_nurbs() {
        out.extend_from_slice(c.ctrl());
        return;
    }
    let mut round = |f: &Frame, r: f64| {
        for k in 0..3 {
            for s in [-r, r] {
                let mut p = f.origin;
                p[k] += s;
                out.push(p);
            }
        }
    };
    match curve.params() {
        Some(CurveParams::Circle { frame, radius }) => round(frame, *radius),
        Some(CurveParams::Ellipse { frame, semi_axis_1, semi_axis_2 }) => round(frame, semi_axis_1.max(*semi_axis_2)),
        Some(CurveParams::Line { frame }) => {
            for t in range {
                out.push(axpy(frame.origin, t, frame.ref_dir));
            }
        }
        None => {}
    }
}
