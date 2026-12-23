//! The surface of a face, resolved to a GEO definition (IO.CAD.STEP.BREP, Design).
//!
//! GEOM maps what has a GEO type of its own. Here come the surfaces that need the face to be
//! mapped at all (an extrusion is bounded by its face) and those that are written in a roundabout
//! way and are analytic: a straight line or a circle swept along or about an axis, and the offset
//! of an analytic surface. The normal of the result may point against the normal of the
//! file's surface; `flipped` says so and the face turns its sense.

use fid_geo_cad::{CurveDef, SurfaceDef, SurfaceParams};
use fid_geo_nurbs::{
    invert_surface, surface_normal, AnalyticSurface, Cone, Curve, Cylinder, InvertError, NurbsSurface,
    NurbsSurfaceParts, Placement, Plane, Sphere, Surface, Torus,
};

use super::edge::{dist, frame_of, resolve, Shape};
use crate::geom::approx::offset as approximate;
use crate::geom::place::{axis1, axpy, cross, dot, norm, scale, sub, unit, vector3};
use crate::geom::read::{arg, arity, boolean, get, real, reference};
use crate::geom::surface::{analytic, bspline_surface, extrusion, revolution};
use crate::geom::{classify, Approx, Fail, GeomOptions, GeomWarning, Kind, ParamBox, SurfaceRef, Units};
use crate::P21File;

/// Opposite rows of control points closer than this make a surface closed.
const CLOSED_M: f64 = 1e-9;
/// Ends of a surface this close, in metres, are one seam unless the face has an edge of its own along each
/// of them. The same bound holds for an edge off its face.
const NEARLY_CLOSED_M: f64 = 1e-4;
/// How much wider than the gap between them a surface is that its two ends close.
const CLOSED_REL: f64 = 10.0;
/// Where an edge is looked at, as fractions of its range: whether it runs along an end of the surface.
const LOOKS: [f64; 5] = [0.03, 0.27, 0.5, 0.73, 0.97];
/// Sine of the angle below which two directions count as parallel, and cosine below which they
/// count as perpendicular. A sweep is replaced by the analytic surface only then.
const PARALLEL: f64 = 1e-12;
/// Basis surfaces followed from one face.
const MAX_DEPTH: usize = 8;

/// A resolved surface.
#[derive(Debug, Clone)]
pub(crate) struct Resolved {
    pub def: Def,
    pub flipped: bool,
    pub approx: Option<Approx>,
}

#[derive(Debug, Clone)]
pub(crate) enum Def {
    Analytic(AnalyticSurface),
    Nurbs(NurbsSurface),
}

fn exact(def: Def) -> Resolved {
    Resolved { def, flipped: false, approx: None }
}

/// An edge of a face, and whether the face uses it twice.
pub(crate) struct Side<'a> {
    pub curve: &'a CurveDef,
    pub range: [f64; 2],
    pub twice: bool,
}

impl Resolved {
    /// The surface of the face with these edges, and how far its ends are apart where it was closed.
    pub(crate) fn definition(self, at: u64, sides: &[Side<'_>]) -> Result<(SurfaceDef, f64), Fail> {
        let bad = |_| Fail::Malformed { at, what: "surface" };
        match self.def {
            Def::Analytic(a) => SurfaceDef::analytic(params(&a)).map(|s| (s, 0.0)).map_err(bad),
            Def::Nurbs(n) => {
                let (n, gap) = closed(n, at, sides)?;
                SurfaceDef::nurbs(n).map(|s| (s, gap)).map_err(bad)
            }
        }
    }
}

fn params(a: &AnalyticSurface) -> SurfaceParams {
    match a {
        AnalyticSurface::Plane(p) => SurfaceParams::Plane { frame: frame_of(p.placement()) },
        AnalyticSurface::Cylinder(c) => SurfaceParams::Cylinder { frame: frame_of(c.placement()), radius: c.radius() },
        AnalyticSurface::Cone(c) => {
            SurfaceParams::Cone { frame: frame_of(c.placement()), radius: c.radius(), half_angle: c.half_angle() }
        }
        AnalyticSurface::Sphere(s) => SurfaceParams::Sphere { frame: frame_of(s.placement()), radius: s.radius() },
        AnalyticSurface::Torus(t) => {
            let (major_radius, minor_radius) = t.radii();
            SurfaceParams::Torus { frame: frame_of(t.placement()), major_radius, minor_radius }
        }
    }
}

/// A B-spline surface at `s` across and `t` along its ends in one direction.
fn across(n: &NurbsSurface, along_u: bool, s: f64, t: f64) -> Result<[f64; 3], Fail> {
    let d = if along_u { n.eval(s, t, 0) } else { n.eval(t, s, 0) };
    Ok(d.map_err(|_| Fail::NonFinite)?.p)
}

/// The largest distance between the two ends of the surface in one direction. `None` when they are farther
/// apart than [`NEARLY_CLOSED_M`], are a single point, or the surface between them is not much wider than
/// their distance: that is a narrow strip.
fn gap(n: &NurbsSurface, along_u: bool) -> Result<Option<f64>, Fail> {
    let (u, v) = n.domain();
    let (nu, nv) = n.shape();
    let ((a, b), (lo, hi), steps) = if along_u { (u, v, 2 * nv) } else { (v, u, 2 * nu) };
    let mut first: Option<[f64; 3]> = None;
    let (mut extent, mut worst, mut width) = (0.0f64, 0.0f64, 0.0f64);
    for k in 0..=steps {
        let t = if k == steps { hi } else { lo + (hi - lo) * k as f64 / steps as f64 };
        let (p, q) = (across(n, along_u, a, t)?, across(n, along_u, b, t)?);
        worst = worst.max(dist(p, q));
        if worst > NEARLY_CLOSED_M {
            return Ok(None);
        }
        extent = extent.max(dist(p, *first.get_or_insert(p)));
        for part in [0.25, 0.5, 0.75] {
            width = width.max(dist(p, across(n, along_u, a + part * (b - a), t)?));
        }
    }
    let far = CLOSED_REL * worst;
    Ok((extent > CLOSED_M && (worst <= CLOSED_M || (extent > far && width > far))).then_some(worst))
}

/// Which end of the surface the edge runs along, everywhere within `within`: 0, 1, or none.
fn end_of(n: &NurbsSurface, along_u: bool, side: &Side<'_>, within: f64) -> Result<Option<usize>, Fail> {
    let (u, v) = n.domain();
    let (a, b) = if along_u { u } else { v };
    let mut sum = [0.0f64; 2];
    for part in LOOKS {
        let t = side.range[0] + part * (side.range[1] - side.range[0]);
        let p = match (side.curve.as_analytic(), side.curve.as_nurbs()) {
            (Some(c), _) => c.eval(t, 0).map(|d| d.p).map_err(|_| Fail::NonFinite)?,
            (_, Some(c)) => c.eval(t, 0).map(|d| d.p).map_err(|_| Fail::NonFinite)?,
            _ => return Ok(None),
        };
        let foot = match invert_surface(n, p) {
            Ok(i) | Err(InvertError::NonConvergence { best: i }) => i,
            Err(_) => return Ok(None),
        };
        let along = if along_u { foot.v } else { foot.u };
        let d = [dist(p, across(n, along_u, a, along)?), dist(p, across(n, along_u, b, along)?)];
        if d[0] > within && d[1] > within {
            return Ok(None);
        }
        sum = [sum[0] + d[0], sum[1] + d[1]];
    }
    Ok(Some(usize::from(sum[1] < sum[0])))
}

/// Marks a B-spline surface periodic in each direction in which its two ends are one curve that is not a
/// single point; with it the largest distance that is left between such ends.
///
/// The digits of a file or the tolerance of its writer can leave a gap. Then the edges of the face decide:
/// a slot has an edge along each end, a seam has one that the face uses twice, and a face that is only a
/// part of the way round has one at most. An edge used twice along the end of a surface that is not closed has
/// the face on one side only, so the outline has no inside: that face is refused.
fn closed(n: NurbsSurface, at: u64, sides: &[Side<'_>]) -> Result<(NurbsSurface, f64), Fail> {
    let mut left = 0.0f64;
    let mut ends = |along_u: bool| -> Result<bool, Fail> {
        let Some(gap) = gap(&n, along_u)? else {
            for s in sides.iter().filter(|s| s.twice) {
                if end_of(&n, along_u, s, NEARLY_CLOSED_M)?.is_some() {
                    return Err(Fail::Malformed { at, what: "surface that is not closed at its seam" });
                }
            }
            return Ok(false);
        };
        if gap > CLOSED_M {
            let mut own = [false; 2];
            let mut seam = false;
            for s in sides {
                if let Some(end) = end_of(&n, along_u, s, 2.0 * gap)? {
                    seam |= s.twice;
                    own[end] = true;
                }
            }
            if own == [true; 2] && !seam {
                return Ok(false);
            }
            left = left.max(gap);
        }
        Ok(true)
    };
    let (periodic_u, periodic_v) = (ends(true)?, ends(false)?);
    if !periodic_u && !periodic_v {
        return Ok((n, 0.0));
    }
    let parts = NurbsSurfaceParts { periodic_u, periodic_v, ..n.into_parts() };
    Ok((NurbsSurface::new(parts).map_err(|err| Fail::Nurbs { at: 0, err })?, left))
}

/// Whether the normal of `a` at `p` is opposed to `n`.
fn opposed(a: &AnalyticSurface, p: [f64; 3], n: [f64; 3], at: u64) -> Result<bool, Fail> {
    let f = a.invert(p).map_err(|err| Fail::Geo { at, err })?;
    let d = a.eval(f.u, f.v, 1).map_err(|_| Fail::NonFinite)?;
    let (Some(su), Some(sv)) = (d.su, d.sv) else { return Err(Fail::NonFinite) };
    match surface_normal(su, sv) {
        Ok(Some(m)) => Ok(dot(m, n) < 0.0),
        _ => Err(Fail::DegenerateNormal),
    }
}

fn swept(a: AnalyticSurface, p: [f64; 3], n: [f64; 3], at: u64) -> Result<Resolved, Fail> {
    let flipped = opposed(&a, p, n, at)?;
    Ok(Resolved { def: Def::Analytic(a), flipped, approx: None })
}

fn placed(origin: [f64; 3], axis: [f64; 3], toward: [f64; 3], at: u64) -> Result<Placement, Fail> {
    Placement::new(origin, axis, toward).map_err(|err| Fail::Geo { at, err })
}

/// The surface of entity `n` for a face whose boundary lies in the hull of `points`.
pub(crate) fn surface(
    file: &P21File,
    n: u64,
    units: Units,
    points: &[[f64; 3]],
    opts: &GeomOptions,
    warnings: &mut Vec<GeomWarning>,
) -> Result<Resolved, Fail> {
    // Bounded surfaces and offsets on the way, outermost first.
    let mut offsets: Vec<f64> = Vec::new();
    let mut flipped = false;
    let mut at = n;
    for _ in 0..MAX_DEPTH {
        let inst = get(file, at)?;
        let kind = classify(inst);
        if let [(name, p)] = inst.parts.as_slice() {
            match name.as_str() {
                "RECTANGULAR_TRIMMED_SURFACE" => {
                    arity(p, 8, at)?;
                    let turned = boolean(arg(p, 6, at)?, at)? != boolean(arg(p, 7, at)?, at)?;
                    flipped ^= turned;
                    if turned {
                        offsets.iter_mut().for_each(|d| *d = -*d);
                    }
                    at = reference(arg(p, 1, at)?, at)?;
                    continue;
                }
                "CURVE_BOUNDED_SURFACE" => {
                    arity(p, 4, at)?;
                    at = reference(arg(p, 1, at)?, at)?;
                    continue;
                }
                "OFFSET_SURFACE" => {
                    arity(p, 4, at)?;
                    offsets.push(real(arg(p, 2, at)?, at)? * units.length);
                    at = reference(arg(p, 1, at)?, at)?;
                    continue;
                }
                _ => {}
            }
        }
        let reach = offsets.iter().fold(0.0, |a: f64, d| a + d.abs());
        let mut base = match kind {
            Kind::Plane | Kind::Cylinder | Kind::Cone | Kind::Sphere | Kind::Torus => {
                exact(Def::Analytic(analytic(file, inst, kind, units, warnings)?))
            }
            Kind::BsplineSurface => exact(Def::Nurbs(bspline_surface(file, inst, units)?)),
            Kind::Extrusion => extruded(file, at, units, points, reach)?,
            Kind::Revolution => revolved(file, at, units)?,
            _ => return Err(Fail::Unsupported { at }),
        };
        let total = offsets.iter().fold(0.0, |a: f64, d| a + d);
        if total != 0.0 {
            base = offset(base, total, opts, at)?;
        }
        base.flipped ^= flipped;
        return Ok(base);
    }
    Err(Fail::Unsupported { at })
}

/// `surface_of_linear_extrusion`.
fn extruded(file: &P21File, n: u64, units: Units, points: &[[f64; 3]], reach: f64) -> Result<Resolved, Fail> {
    let inst = get(file, n)?;
    let [(_, p)] = inst.parts.as_slice() else { return Err(Fail::Malformed { at: n, what: "unexpected_entity_type" }) };
    arity(p, 3, n)?;
    let c_n = reference(arg(p, 1, n)?, n)?;
    let v = vector3(file, reference(arg(p, 2, n)?, n)?, units)?;
    let along = unit(v, n)?;
    let profile = resolve(file, c_n, units)?;
    let turn = if profile.reversed { -1.0 } else { 1.0 };
    match &profile.shape {
        Shape::Line(l) => {
            let (o, x) = (l.placement().origin(), l.placement().ref_dir());
            let normal = cross(scale(turn, x), along);
            let plane = AnalyticSurface::Plane(Plane::new(placed(o, unit(normal, n)?, x, n)?));
            return Ok(exact(Def::Analytic(plane)));
        }
        Shape::Circle(c) if norm(cross(c.placement().axis(), along))? <= PARALLEL => {
            let pl = c.placement();
            let cylinder = Cylinder::new(*pl, c.radius()).map_err(|err| Fail::Geo { at: n, err })?;
            let start = axpy(pl.origin(), c.radius(), pl.ref_dir());
            let normal = cross(scale(turn, pl.y_dir()), along);
            return swept(AnalyticSurface::Cylinder(cylinder), start, normal, n);
        }
        _ => {}
    }
    // The range of v that covers the face: q . V between those of the profile and the face.
    let whole = extrusion(file, inst, units, None)?;
    let SurfaceRef::Extrusion { nurbs, .. } = &whole else { return Err(Fail::Unsupported { at: n }) };
    let span = |points: &mut dyn Iterator<Item = [f64; 3]>| {
        points.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), q| {
            let h = dot(q, along);
            (if h < lo { h } else { lo }, if h > hi { h } else { hi })
        })
    };
    let (_, nv) = nurbs.shape();
    let (c_lo, c_hi) = span(&mut nurbs.ctrl().iter().copied().step_by(nv.max(1)));
    let (q_lo, q_hi) = span(&mut points.iter().copied());
    let length = norm(v)?;
    let (lo, hi) = ((q_lo - c_hi - reach) / length, (q_hi - c_lo + reach) / length);
    if !(lo.is_finite() && hi.is_finite() && lo <= hi) {
        return Err(Fail::BadDomain);
    }
    let margin = 0.01 * (hi - lo) + 1e-6 / length;
    let b = ParamBox { u: (0.0, 1.0), v: (lo - margin, hi + margin) };
    match extrusion(file, inst, units, Some(&b))? {
        SurfaceRef::Extrusion { nurbs, .. } => Ok(exact(Def::Nurbs(nurbs))),
        _ => Err(Fail::Unsupported { at: n }),
    }
}

/// `surface_of_revolution`: of a straight line a cylinder, a cone or a plane, else NURBS.
fn revolved(file: &P21File, n: u64, units: Units) -> Result<Resolved, Fail> {
    let inst = get(file, n)?;
    let [(_, p)] = inst.parts.as_slice() else { return Err(Fail::Malformed { at: n, what: "unexpected_entity_type" }) };
    arity(p, 3, n)?;
    let profile = resolve(file, reference(arg(p, 1, n)?, n)?, units)?;
    if let Shape::Line(l) = &profile.shape {
        let (foot, axis) = axis1(file, reference(arg(p, 2, n)?, n)?, units)?;
        let (o, x) = (l.placement().origin(), l.placement().ref_dir());
        let turn = if profile.reversed { -1.0 } else { 1.0 };
        // A point of the line that is not on the axis, and its radius vector.
        let radius = |q: [f64; 3]| sub(sub(q, foot), scale(dot(sub(q, foot), axis), axis));
        let step = norm(sub(o, foot))? + 1.0;
        let mut q = o;
        if norm(radius(q))? <= 1e-6 {
            q = axpy(o, step, x);
        }
        let r_vec = radius(q);
        let r = norm(r_vec)?;
        let out = unit(r_vec, n)?;
        // The normal of the sweep there: the direction of the turn times that of the line.
        let normal = cross(cross(axis, out), scale(turn, x));
        let (rise, across) = (dot(x, axis), dot(x, out));
        let skew = dot(x, cross(axis, out)).abs();
        if skew > PARALLEL {
            return Err(Fail::Unsupported { at: n });
        }
        let height = axpy(foot, dot(sub(q, foot), axis), axis);
        let geo = |err| Fail::Geo { at: n, err };
        let a = if across.abs() <= PARALLEL {
            AnalyticSurface::Cylinder(Cylinder::new(placed(height, axis, out, n)?, r).map_err(geo)?)
        } else if rise.abs() <= PARALLEL {
            AnalyticSurface::Plane(Plane::new(placed(height, axis, out, n)?))
        } else {
            // The radius grows along the axis of a cone.
            let up = if (across > 0.0) == (rise > 0.0) { axis } else { scale(-1.0, axis) };
            let angle = fid_num::f::atan2(across.abs(), rise.abs()).map_err(|_| Fail::NonFinite)?;
            AnalyticSurface::Cone(Cone::new(placed(height, up, out, n)?, r, angle).map_err(geo)?)
        };
        return swept(a, q, normal, n);
    }
    match revolution(file, inst, units)? {
        SurfaceRef::Revolution { nurbs, .. } => Ok(exact(Def::Nurbs(nurbs))),
        _ => Err(Fail::Unsupported { at: n }),
    }
}

/// The surface at distance `d` along the normal of the file's surface: exact on an analytic
/// surface, else a B-spline with its measured error.
fn offset(base: Resolved, d: f64, opts: &GeomOptions, at: u64) -> Result<Resolved, Fail> {
    let along = if base.flipped { -d } else { d };
    let geo = |err| Fail::Geo { at, err };
    let shifted = |pl: &Placement, by: f64| placed(axpy(pl.origin(), by, pl.axis()), pl.axis(), pl.ref_dir(), at);
    let def = match &base.def {
        Def::Analytic(a) => Def::Analytic(match a {
            AnalyticSurface::Plane(p) => AnalyticSurface::Plane(Plane::new(shifted(p.placement(), along)?)),
            AnalyticSurface::Cylinder(c) => {
                AnalyticSurface::Cylinder(Cylinder::new(*c.placement(), c.radius() + along).map_err(geo)?)
            }
            AnalyticSurface::Sphere(s) => {
                AnalyticSurface::Sphere(Sphere::new(*s.placement(), s.radius() + along).map_err(geo)?)
            }
            AnalyticSurface::Torus(t) => {
                let (major, minor) = t.radii();
                AnalyticSurface::Torus(Torus::new(*t.placement(), major, minor + along).map_err(geo)?)
            }
            AnalyticSurface::Cone(c) => {
                let sin = fid_num::f::sin(c.half_angle()).map_err(|_| Fail::NonFinite)?;
                let cos = fid_num::f::cos(c.half_angle()).map_err(|_| Fail::NonFinite)?;
                // A point moves by d cos outwards and d sin down the axis.
                let place = shifted(c.placement(), -along * sin)?;
                AnalyticSurface::Cone(Cone::new(place, c.radius() + along * cos, c.half_angle()).map_err(geo)?)
            }
        }),
        Def::Nurbs(n) => {
            let (nurbs, approx) = approximate(&SurfaceRef::Nurbs(n.clone()), along, opts, None)?;
            return Ok(Resolved { def: Def::Nurbs(nurbs), flipped: base.flipped, approx: Some(approx) });
        }
    };
    Ok(Resolved { def, flipped: base.flipped, approx: None })
}
