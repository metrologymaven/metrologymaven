//! Edges: the curve, its parameter range between the two vertices, and pcurves.

use core::f64::consts::TAU;

use fid_geo_cad::topo::{Curve2 as TopoCurve2, CurveDef, CurveParams};
use fid_geo_nurbs::{invert_curve, Curve, InvertError, NurbsCurve};

use super::{frame, Cause, Stop, Walk};
use crate::geom::read::{arg, arity, boolean, reference};
use crate::geom::{Curve2, CurveRef, Fail};

/// Curves followed from a trimmed or surface curve to the one that carries the geometry.
const MAX_CURVE_DEPTH: usize = 8;

/// An `edge_curve`, as a GEO edge running along its curve.
#[derive(Debug, Clone)]
pub(super) struct EdgeRec {
    pub curve: CurveDef,
    /// Vertex entity numbers at the start and end of the range.
    pub start: u64,
    pub end: u64,
    pub range: [f64; 2],
    /// True when the STEP edge runs against the curve.
    pub flipped: bool,
    /// The largest distance from a vertex to the curve's end there.
    pub off_curve_m: Option<f64>,
    /// GEO parameter over STEP parameter, when pcurves can be used.
    pub param_factor: Option<f64>,
    /// The pcurves given with the curve; empty for a seam.
    pub pcurves: Vec<u64>,
    /// What is needed to bound the edge in a direction.
    pub bend: Bend,
}

/// A superset of an edge, for bounding it.
#[derive(Debug, Clone)]
pub(super) struct Bend {
    points: Vec<[f64; 3]>,
    radius: f64,
}

impl Bend {
    /// Bounds of `p . d` over the edge.
    pub fn extent(&self, d: [f64; 3]) -> (f64, f64) {
        let r = self.radius * dot(d, d).sqrt();
        self.points.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |b, &p| {
            let x = dot(p, d);
            super::widen(super::widen(b, x - r), x + r)
        })
    }
}

pub(super) fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    let s = a[0] * b[0] + a[1] * b[1];
    s + a[2] * b[2]
}

pub(super) fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    dot(d, d).sqrt()
}

/// What follows from an edge's curve entity.
struct Basis<'g> {
    curve: &'g CurveRef,
    /// False when a `trimmed_curve` runs against its basis.
    forward: bool,
    trimmed: bool,
    pcurves: Vec<u64>,
}

impl<'a> Walk<'a> {
    /// The point of a `vertex_point`.
    pub(super) fn vertex_point(&self, n: u64) -> Result<[f64; 3], Stop> {
        let (name, p) = self.record(n)?;
        if name != "VERTEX_POINT" {
            return Err(Fail::Malformed { at: n, what: "expected_vertex_point" }.into());
        }
        arity(p, 2, n)?;
        let point = reference(arg(p, 1, n)?, n)?;
        self.geom.points.get(&point).copied().ok_or_else(|| self.missing(point, n))
    }

    /// The edge `n`, built once.
    pub(super) fn edge(&mut self, n: u64, tol: f64) -> Result<EdgeRec, Stop> {
        if let Some(known) = self.edges.get(&n) {
            return known.clone().map_err(Stop::Omit);
        }
        let made = match self.make_edge(n, tol) {
            Ok(e) => Ok(e),
            Err(Stop::Omit(c)) => Err(c),
            Err(e) => return Err(e),
        };
        self.edges.insert(n, made.clone());
        made.map_err(Stop::Omit)
    }

    /// Follows surface curves and trimmed curves down to a line, conic or B-spline.
    fn basis(&self, curve: u64, edge: u64) -> Result<Basis<'a>, Stop> {
        let geom = self.geom;
        let mut out: Option<(bool, bool, Vec<u64>)> = None;
        let mut at = curve;
        for _ in 0..MAX_CURVE_DEPTH {
            let Some(c) = geom.curves.get(&at) else { return Err(self.missing(at, edge)) };
            let (forward, trimmed, pcurves) = out.take().unwrap_or((true, false, Vec::new()));
            out = Some(match c {
                CurveRef::Surface { curve_3d, associated, seam, .. } => {
                    at = *curve_3d;
                    (forward, trimmed, if *seam { Vec::new() } else { associated.clone() })
                }
                CurveRef::Trimmed(t) => {
                    at = t.basis;
                    (forward == t.sense, true, pcurves)
                }
                curve => return Ok(Basis { curve, forward, trimmed, pcurves }),
            });
        }
        Err(Stop::Omit(Cause::GeometrySkipped { at: curve }))
    }

    fn make_edge(&self, n: u64, tol: f64) -> Result<EdgeRec, Stop> {
        let (name, p) = self.record(n)?;
        match name {
            "EDGE_CURVE" => {}
            "EDGE" | "SUBEDGE" => return Err(Stop::Omit(Cause::UnsupportedTopology { at: n })),
            _ => return Err(Fail::Malformed { at: n, what: "expected_edge_curve" }.into()),
        }
        arity(p, 5, n)?;
        let v1 = reference(arg(p, 1, n)?, n)?;
        let v2 = reference(arg(p, 2, n)?, n)?;
        let curve = reference(arg(p, 3, n)?, n)?;
        let same = boolean(arg(p, 4, n)?, n)?;
        let (p1, p2) = (self.vertex_point(v1)?, self.vertex_point(v2)?);
        let basis = self.basis(curve, n)?;
        let flipped = same != basis.forward;
        let (start, end, a, b) = if flipped { (v2, v1, p2, p1) } else { (v1, v2, p1, p2) };
        let skipped = |_: fid_geo_cad::topo::GeomError| Stop::Omit(Cause::GeometrySkipped { at: curve });
        let bad_range = Stop::Omit(Cause::EdgeRange { at: n });
        let conic = |t: (f64, f64)| {
            if start == end {
                [t.0, t.0 + TAU]
            } else if t.1 > t.0 {
                [t.0, t.1]
            } else {
                [t.0, t.1 + TAU]
            }
        };
        let foot = |r: Result<fid_geo_nurbs::CurveFoot, fid_geo_nurbs::AnalyticError>| {
            r.map(|f| f.t).map_err(|_| Stop::Omit(Cause::EdgeRange { at: n }))
        };
        let (def, range, factor, bend) = match basis.curve {
            CurveRef::Line { line, magnitude_m } => {
                let def = CurveDef::analytic(CurveParams::Line { frame: frame(line.placement()) }).map_err(skipped)?;
                let range = [foot(line.invert(a))?, foot(line.invert(b))?];
                (def, range, Some(*magnitude_m), Bend { points: vec![a, b], radius: 0.0 })
            }
            CurveRef::Circle(c) => {
                let params = CurveParams::Circle { frame: frame(c.placement()), radius: c.radius() };
                let range = conic((foot(c.invert(a))?, foot(c.invert(b))?));
                let bend = Bend { points: vec![c.placement().origin()], radius: c.radius() };
                (CurveDef::analytic(params).map_err(skipped)?, range, self.angle, bend)
            }
            CurveRef::Ellipse(e) => {
                let (semi_axis_1, semi_axis_2) = e.semi_axes();
                let params = CurveParams::Ellipse { frame: frame(e.placement()), semi_axis_1, semi_axis_2 };
                let range = conic((foot(e.invert(a))?, foot(e.invert(b))?));
                let radius = if semi_axis_1 > semi_axis_2 { semi_axis_1 } else { semi_axis_2 };
                let bend = Bend { points: vec![e.placement().origin()], radius };
                (CurveDef::analytic(params).map_err(skipped)?, range, self.angle, bend)
            }
            CurveRef::Nurbs(c) | CurveRef::Polyline(c) => {
                let Some(range) = nurbs_range(c, a, b, start == end, tol) else { return Err(bad_range) };
                let bend = Bend { points: c.ctrl().to_vec(), radius: 0.0 };
                (CurveDef::nurbs(c.clone()).map_err(skipped)?, range, Some(1.0), bend)
            }
            CurveRef::Trimmed(_) | CurveRef::Surface { .. } => {
                return Err(Stop::Omit(Cause::GeometrySkipped { at: curve }))
            }
        };
        if !(range[0].is_finite() && range[1].is_finite() && range[0] < range[1]) {
            return Err(bad_range);
        }
        let off = [(range[0], a), (range[1], b)]
            .into_iter()
            .map(|(t, q)| curve_at(&def, t).map(|p| distance(p, q)))
            .try_fold(0.0f64, |m, d| d.map(|d| if d > m { d } else { m }));
        Ok(EdgeRec {
            curve: def,
            start,
            end,
            range,
            flipped,
            off_curve_m: off,
            // A trimmed curve against its basis runs its parameter backwards.
            param_factor: factor.filter(|f| f.is_finite() && *f > 0.0 && (!basis.trimmed || basis.forward)),
            pcurves: basis.pcurves,
            bend,
        })
    }
}

fn curve_at(c: &CurveDef, t: f64) -> Option<[f64; 3]> {
    match (c.as_analytic(), c.as_nurbs()) {
        (Some(a), _) => a.eval(t, 0).ok().map(|d| d.p),
        (None, Some(n)) => n.eval(t, 0).ok().map(|d| d.p),
        (None, None) => None,
    }
}

/// The range of a B-spline curve from `a` to `b`: an end of the curve that lies within `tol` of
/// its vertex is taken as it is, anything else is the closest point. `None` when the closest
/// point cannot be found or the range is not increasing (an edge across the seam of a closed
/// curve, which one increasing range cannot express).
fn nurbs_range(c: &NurbsCurve, a: [f64; 3], b: [f64; 3], closed: bool, tol: f64) -> Option<[f64; 2]> {
    let (lo, hi) = c.domain();
    let near = |t: f64, q: [f64; 3]| c.eval(t, 0).is_ok_and(|d| distance(d.p, q) <= tol);
    let foot = |q| match invert_curve(c, q) {
        Ok(r) => Some(r.t),
        Err(InvertError::NonConvergence { best }) => Some(best.t),
        Err(_) => None,
    };
    if closed {
        // The seam vertex; a vertex elsewhere on the closed curve is off both ends, and is
        // reported as a vertex off its curve.
        return Some([lo, hi]);
    }
    let t0 = if near(lo, a) { lo } else { foot(a)? };
    let t1 = if near(hi, b) { hi } else { foot(b)? };
    (t0 < t1).then_some([t0, t1])
}

/// A mapped pcurve as a GEO pcurve over the edge's own parameter: `factor` is the edge's GEO
/// parameter over its STEP parameter. A B-spline whose domain meets the edge's range within
/// `tol` at both ends is stretched onto it, so that rounding never puts an end outside.
pub(super) fn pcurve(c: &Curve2, factor: f64, range: [f64; 2], tol: f64) -> Option<TopoCurve2> {
    match c {
        Curve2::Line { origin, vector } => TopoCurve2::line(*origin, [vector[0] / factor, vector[1] / factor]).ok(),
        Curve2::Conic { .. } => None,
        Curve2::Nurbs(n) => {
            let (lo, hi) = n.domain();
            let (a, b) = (lo * factor, hi * factor);
            let mut parts = n.clone().into_parts();
            if (a - range[0]).abs() <= tol && (b - range[1]).abs() <= tol {
                let (w, r) = (hi - lo, range[1] - range[0]);
                for k in &mut parts.knots {
                    *k = if *k <= lo {
                        range[0]
                    } else if *k >= hi {
                        range[1]
                    } else {
                        range[0] + ((*k - lo) / w) * r
                    };
                }
            } else if a <= range[0] && range[1] <= b {
                for k in &mut parts.knots {
                    *k *= factor;
                }
            } else {
                return None;
            }
            TopoCurve2::nurbs(NurbsCurve::new(parts).ok()?).ok()
        }
    }
}
