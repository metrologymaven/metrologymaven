//! The surface of a face, resolved to a GEO definition (IO.CAD.STEP.BREP, Design).
//!
//! GEOM maps what has a GEO type of its own. Here come the surfaces that need the face to be
//! mapped at all (an extrusion is bounded by its face) and those that are written in a roundabout
//! way and are analytic: a straight line or a circle swept along or about an axis, and the offset
//! of an analytic surface. The normal of the result may point against the normal of the
//! file's surface; `flipped` says so and the face turns its sense.

use fid_geo_cad::{SurfaceDef, SurfaceParams};
use fid_geo_nurbs::{
    invert_surface, surface_normal, AnalyticSurface, Cone, Cylinder, InvertError, NurbsSurface, NurbsSurfaceParts,
    Placement, Plane, Sphere, Surface, Torus,
};

use super::edge::{dist, frame_of, resolve, Shape};
use crate::geom::approx::{offset as approximate, Part};
use crate::geom::place::{axis1, axpy, cross, dot, norm, scale, sub, unit, vector3};
use crate::geom::read::{arg, arity, boolean, get, real, reference};
use crate::geom::surface::{analytic, bspline_surface, extrusion, revolution};
use crate::geom::{classify, Approx, Fail, GeomOptions, GeomWarning, Kind, ParamBox, SurfaceRef, Units};
use crate::P21File;

/// Opposite rows of control points closer than this make a surface closed.
const CLOSED_M: f64 = 1e-9;
/// Sine of the angle below which two directions count as parallel, and cosine below which they
/// count as perpendicular. A sweep is replaced by the analytic surface only then.
const PARALLEL: f64 = 1e-12;
/// How far beyond the feet of its boundary an offset is made, as a part of their box; the boundary is looked
/// at in points only.
const MARGIN: f64 = 0.1;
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

impl Resolved {
    pub(crate) fn definition(self, at: u64) -> Result<SurfaceDef, Fail> {
        let bad = |_| Fail::Malformed { at, what: "surface" };
        match self.def {
            Def::Analytic(a) => SurfaceDef::analytic(params(&a)).map_err(bad),
            Def::Nurbs(n) => SurfaceDef::nurbs(closed(n)?).map_err(bad),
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

/// Marks a B-spline surface periodic in each direction in which its two ends are one curve that
/// is not a single point.
fn closed(n: NurbsSurface) -> Result<NurbsSurface, Fail> {
    let ((u0, u1), (v0, v1)) = n.domain();
    let ends = |along_u: bool| -> Result<bool, Fail> {
        let (nu, nv) = n.shape();
        let steps = 2 * if along_u { nv } else { nu };
        let (lo, hi) = if along_u { (v0, v1) } else { (u0, u1) };
        let mut first: Option<[f64; 3]> = None;
        let mut extent = 0.0f64;
        for k in 0..=steps {
            let t = if k == steps { hi } else { lo + (hi - lo) * k as f64 / steps as f64 };
            let at = |s: f64| if along_u { n.eval(s, t, 0) } else { n.eval(t, s, 0) };
            let (a, b) = if along_u { (u0, u1) } else { (v0, v1) };
            let (p, q) = (at(a).map_err(|_| Fail::NonFinite)?.p, at(b).map_err(|_| Fail::NonFinite)?.p);
            if dist(p, q) > CLOSED_M {
                return Ok(false);
            }
            extent = extent.max(dist(p, *first.get_or_insert(p)));
        }
        Ok(extent > CLOSED_M)
    };
    let (periodic_u, periodic_v) = (ends(true)?, ends(false)?);
    if !periodic_u && !periodic_v {
        return Ok(n);
    }
    let parts = NurbsSurfaceParts { periodic_u, periodic_v, ..n.into_parts() };
    NurbsSurface::new(parts).map_err(|err| Fail::Nurbs { at: 0, err })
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
    bound: &dyn Fn() -> Vec<[f64; 3]>,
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
            base = offset(base, total, bound, opts, at)?;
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

/// The part of the parameters that a face uses whose boundary goes through `bound`, with a margin and
/// without; `None` for all of them. Programs carry a surface on beyond its face, where it can fold and has no offset.
fn used(n: &NurbsSurface, d: f64, bound: &[[f64; 3]]) -> Option<(ParamBox, ParamBox)> {
    if n.periodic_u() || n.periodic_v() || bound.is_empty() {
        return None;
    }
    let mut all = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
    for &q in bound {
        let (Ok(i) | Err(InvertError::NonConvergence { best: i })) = invert_surface(n, q) else { return None };
        // Where the surface is bent more than the offset, another place can be nearer than the right one.
        if (i.distance - d).abs() > 0.05 * d {
            return None;
        }
        for (r, x) in all.iter_mut().zip([i.u, i.v]) {
            *r = [r[0].min(x), r[1].max(x)];
        }
    }
    let (du, dv) = n.domain();
    let sides = [(all[0], du, n.knots_u().as_slice()), (all[1], dv, n.knots_v().as_slice())];
    let [u, v] = sides.map(|([lo, hi], (from, to), knots)| {
        let still = 1e-6 * (to - from);
        let margin = MARGIN * (hi - lo) + still;
        // At a knot the offset can have a kink. Where the face ends there, so does the approximation.
        let below = knots.iter().copied().filter(|k| (lo - margin..=lo + still).contains(k));
        let above = knots.iter().copied().filter(|k| (hi - still..=hi + margin).contains(k));
        (below.fold((lo - margin).max(from), f64::max), above.fold((hi + margin).min(to), f64::min))
    });
    let inner = ParamBox { u: all[0].into(), v: all[1].into() };
    Some((ParamBox { u, v }, inner)).filter(|(b, _)| b.u.0 < b.u.1 && b.v.0 < b.v.1)
}

/// The surface at distance `d` along the normal of the file's surface: exact on an analytic
/// surface, else a B-spline with its measured error.
fn offset(
    base: Resolved,
    d: f64,
    bound: &dyn Fn() -> Vec<[f64; 3]>,
    opts: &GeomOptions,
    at: u64,
) -> Result<Resolved, Fail> {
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
            let part = used(n, along.abs(), &bound());
            let part = Part { outer: part.map(|p| p.0), inner: part.map(|p| p.1), even: true };
            let (nurbs, approx) = approximate(&SurfaceRef::Nurbs(n.clone()), along, opts, &part)?;
            return Ok(Resolved { def: Def::Nurbs(nurbs), flipped: base.flipped, approx: Some(approx) });
        }
    };
    Ok(Resolved { def, flipped: base.flipped, approx: None })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use fid_geo_nurbs::NurbsSurfaceParts;

    /// A flat square of 10 x 1 over `u` in 0 to 10 with knots at 4 and 6, bent up beyond `u = 6` when asked.
    fn sheet(bent: bool) -> NurbsSurface {
        let xs = [0.0, 4.0, 6.0, 10.0];
        let ctrl = xs.iter().flat_map(|&x| [0.0, 1.0].map(|y| [x, y, if bent && x > 6.0 { 4.0 } else { 0.0 }]));
        NurbsSurface::new(NurbsSurfaceParts {
            degree_u: 1,
            degree_v: 1,
            knots_u: vec![0.0, 0.0, 4.0, 6.0, 10.0, 10.0],
            knots_v: vec![0.0, 0.0, 1.0, 1.0],
            n_u: 4,
            n_v: 2,
            ctrl: ctrl.collect(),
            weights: None,
            periodic_u: false,
            periodic_v: false,
        })
        .unwrap()
    }

    fn near(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4
    }

    #[test]
    fn the_part_a_face_uses_has_a_margin_and_ends_at_knots() {
        let n = sheet(false);
        let at = |x: f64, y: f64| [x, y, 0.5];
        // The extremes are in the middle of the list: every point counts.
        let bound = [at(2.0, 0.5), at(1.0, 0.2), at(3.0, 0.8), at(2.0, 0.5)];
        let (outer, inner) = used(&n, 0.5, &bound).unwrap();
        assert!(near(inner.u, (1.0, 3.0)) && near(inner.v, (0.2, 0.8)), "{inner:?}");
        assert!(near(outer.u, (0.8, 3.2)) && near(outer.v, (0.14, 0.86)), "{outer:?}");
        // From the knot at 4, and to the one at 6: beyond either there can be a kink.
        let (outer, _) = used(&n, 0.5, &[at(4.0, 0.2), at(6.0, 0.8)]).unwrap();
        assert!(near(outer.u, (4.0, 6.0)), "{outer:?}");
        // A knot within the margin ends it as well.
        let (outer, _) = used(&n, 0.5, &[at(1.0, 0.2), at(3.9, 0.8)]).unwrap();
        assert!(near(outer.u, (0.71, 4.0)), "{outer:?}");
        // The margin does not leave the surface.
        let (outer, _) = used(&n, 0.5, &[at(0.1, 0.0), at(3.0, 1.0)]).unwrap();
        assert!(outer.u.0 == 0.0 && outer.v == (0.0, 1.0), "{outer:?}");
    }

    #[test]
    fn a_boundary_that_is_not_at_the_distance_says_nothing_about_the_part() {
        let n = sheet(true);
        assert!(used(&n, 0.5, &[[1.0, 0.2, 0.5], [3.0, 0.8, 0.5]]).is_some());
        // The second point is as far from the flat part as asked, and nearer to the bent one.
        assert!(used(&n, 2.0, &[[1.0, 0.2, 2.0], [6.5, 0.8, 2.0]]).is_none());
        assert!(used(&n, 0.5, &[]).is_none());
    }
}
