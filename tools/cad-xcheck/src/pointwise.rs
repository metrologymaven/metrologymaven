//! Check 3, one curve or surface at a time: evaluation, normals and closest-point distance of
//! both kernels against [`crate::exact`].

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use fid_geo_nurbs::{
    invert_curve, invert_surface, AnalyticCurve, AnalyticSurface, Curve as _, InvertError, NurbsCurve, NurbsCurveParts,
    NurbsSurface, NurbsSurfaceParts, Placement, Surface as _,
};
use springrep::geom::{self, Curve as SCurve, Surface as SSurface};

use crate::{
    dd::{dd3, norm, sub, Dd, Real, V},
    err,
    exact::{Patch, Quadric, Spline},
    parts::{metres, v3, Place, IDENTITY, P3, SKEW},
    report::{angle, dist, Report, Rng, Who, T_ANG, T_EVAL, T_LIN},
    Res,
};

fn off(a: P3, exact: V<Dd>) -> f64 {
    norm(sub(dd3(a), exact)).f()
}

fn mm(p: P3) -> P3 {
    p.map(|x| x * 1000.0)
}

fn placement(at: &Place) -> Res<Placement> {
    Placement::new(metres(at.t), at.dir([0.0, 0.0, 1.0]), at.dir([1.0, 0.0, 0.0])).map_err(err)
}

fn ours(q: Quadric, at: &Place) -> Res<AnalyticSurface> {
    let pl = placement(at)?;
    Ok(match q {
        Quadric::Plane => AnalyticSurface::Plane(fid_geo_nurbs::Plane::new(pl)),
        Quadric::Cylinder(r) => AnalyticSurface::Cylinder(fid_geo_nurbs::Cylinder::new(pl, r / 1e3).map_err(err)?),
        Quadric::Cone(r, a) => AnalyticSurface::Cone(fid_geo_nurbs::Cone::new(pl, r / 1e3, a).map_err(err)?),
        Quadric::Sphere(r) => AnalyticSurface::Sphere(fid_geo_nurbs::Sphere::new(pl, r / 1e3).map_err(err)?),
        Quadric::Torus(m, r) => AnalyticSurface::Torus(fid_geo_nurbs::Torus::new(pl, m / 1e3, r / 1e3).map_err(err)?),
    })
}

fn theirs(q: Quadric, at: &Place) -> Res<SSurface> {
    let frame = at.frame()?;
    Ok(match q {
        Quadric::Plane => SSurface::Plane(geom::Plane { frame }),
        Quadric::Cylinder(radius) => SSurface::Cylinder(geom::Cylinder { frame, radius }),
        Quadric::Cone(radius, half_angle) => SSurface::Cone(geom::Cone { frame, radius, half_angle }),
        Quadric::Sphere(radius) => SSurface::Sphere(geom::Sphere { frame, radius }),
        Quadric::Torus(major, minor) => SSurface::Torus(geom::Torus { frame, major, minor }),
    })
}

pub fn analytic_surfaces(r: &mut Report) -> Res<()> {
    let shapes = [
        Quadric::Plane,
        Quadric::Cylinder(12.5),
        Quadric::Cone(15.0, 0.42),
        Quadric::Cone(0.0, 1.2),
        Quadric::Sphere(17.0),
        Quadric::Torus(30.0, 7.0),
    ];
    for q in shapes {
        for at in [IDENTITY, SKEW] {
            let (a, b) = (ours(q, &at)?, theirs(q, &at)?);
            let mut rng = Rng::new(&format!("{q:?}{}", at.den));
            // Parameters: seeded, then seams, poles and their neighbourhoods.
            let vs: Vec<f64> = match q {
                Quadric::Sphere(_) => {
                    let ladder = (1..=9).map(|k| FRAC_PI_2 - 10f64.powi(-k));
                    ladder.clone().chain(ladder.map(|v| -v)).chain([FRAC_PI_2, -FRAC_PI_2, 0.0]).collect()
                }
                Quadric::Torus(..) => vec![0.0, FRAC_PI_2, PI, 1.5 * PI, TAU],
                Quadric::Cone(r0, h) => {
                    let apex = -r0 / h.tan();
                    let ladder = (0..=7).map(|k| 10f64.powi(-k));
                    ladder.clone().map(|d| apex + d).chain(ladder.map(|d| apex - d)).chain([0.0]).collect()
                }
                _ => vec![0.0, 40.0, -40.0],
            };
            let us = [0.0, FRAC_PI_2, PI, 1.5 * PI, TAU, 1e-9, TAU - 1e-9];
            let mut uv: Vec<[f64; 2]> = vs.iter().flat_map(|&v| us.iter().map(move |&u| [u, v])).collect();
            for _ in 0..400 {
                let v = match q {
                    Quadric::Sphere(_) => rng.within(-FRAC_PI_2, FRAC_PI_2),
                    Quadric::Torus(..) => rng.within(0.0, TAU),
                    _ => rng.within(-60.0, 60.0),
                };
                uv.push([rng.within(0.0, TAU), v]);
            }
            for [u, v] in uv {
                let here = || format!("{q:?} den {} at u {u:e} v {v:e}", at.den);
                let (l, n) = q.eval(u, v);
                let x = at.point_dd(l);
                // Lengths are metres in our parameters and arc length along springrep's cone.
                let (uo, vo) = match q {
                    Quadric::Plane => (u / 1e3, v / 1e3),
                    Quadric::Cylinder(_) | Quadric::Cone(..) => (u, v / 1e3),
                    _ => (u, v),
                };
                let vs = if let Quadric::Cone(_, h) = q { v / h.cos() } else { v };
                let id = format!("3 {}: point", q.name());
                r.diff(&id, Who::Ours, off(mm(a.eval(uo, vo, 0).map_err(err)?.p), x), T_EVAL, "mm", here);
                r.diff(&id, Who::Springrep, off(b.eval(u, vs).to_array(), x), T_EVAL, "mm", here);
                let Some(n) = n.map(|n| at.dir_dd(n).map(|c| c.f())) else { continue };
                // Within 1e-6 mm of an apex the radius itself is rounding noise of the sum.
                let steep = matches!(q, Quadric::Cone(r0, h) if (v * h.tan() + r0).abs() < 1e-6);
                if steep {
                    continue;
                }
                let id = format!("3 {}: normal", q.name());
                match a.normal(uo, vo).map_err(err)? {
                    Some(m) => r.diff(&id, Who::Ours, angle(m, n), T_ANG, "rad", here),
                    None => r.diff(&id, Who::Ours, f64::NAN, T_ANG, "rad", here),
                }
                r.diff(&id, Who::Springrep, angle(b.normal(u, vs).to_array(), n), T_ANG, "rad", here);
            }
            // Queries: seeded round the surface, on it, near it, on the axis, at the centre.
            let mut ps: Vec<P3> = (0..400).map(|_| rng.point([[-45.0; 3], [45.0; 3]], 0.0)).collect();
            for k in 0..=8 {
                let e = 10f64.powi(-k);
                ps.extend([
                    [0.0, 0.0, e],
                    [0.0, 0.0, -20.0 * e],
                    [e, 0.0, 5.0],
                    [0.0, -e, -11.0],
                    [30.0 + e, 0.0, 0.0],
                ]);
                let (l, _) = q.eval(rng.within(0.0, TAU), rng.within(-1.5, 1.5));
                let l = l.map(|c| c.f());
                ps.push([l[0] + e, l[1] - e, l[2] + e]);
            }
            ps.extend([[0.0; 3], [0.0, 0.0, 17.0], [30.0, 0.0, 0.0], [0.0, 25.0, 0.0]]);
            for l in ps {
                let p = at.point(l);
                let here = || format!("{q:?} den {} query local {l:?}", at.den);
                let x = q.distance(at.local_dd(p));
                let id = format!("3 {}: closest distance", q.name());
                let foot = a.invert(metres(p)).map_err(err)?;
                r.diff(&id, Who::Ours, foot.distance * 1e3 - x, T_LIN, "mm", here);
                r.diff(&id, Who::Ours, dist(mm(foot.foot), p) - x, T_LIN, "mm", here);
                let s = b.project(v3(p));
                r.diff(&id, Who::Springrep, dist(b.eval(s.x, s.y).to_array(), p) - x, T_LIN, "mm", here);
            }
        }
    }
    Ok(())
}

pub fn conics(r: &mut Report) -> Res<()> {
    for at in [IDENTITY, SKEW] {
        let (pl, frame) = (placement(&at)?, at.frame()?);
        for (name, a, b) in
            [("line", 0.0, 0.0), ("circle", 14.0, 14.0), ("ellipse", 25.0, 4.0), ("ellipse", 10.0, 9.99)]
        {
            let (o, s, range) = match name {
                "line" => (
                    AnalyticCurve::Line(fid_geo_nurbs::Line::new(pl)),
                    SCurve::Line(geom::Line { origin: frame.origin, dir: frame.x }),
                    (-100.0, 100.0),
                ),
                "circle" => (
                    AnalyticCurve::Circle(fid_geo_nurbs::Circle::new(pl, a / 1e3).map_err(err)?),
                    SCurve::Circle(geom::Circle { frame, radius: a }),
                    (0.0, TAU),
                ),
                _ => (
                    AnalyticCurve::Ellipse(fid_geo_nurbs::Ellipse::new(pl, a / 1e3, b / 1e3).map_err(err)?),
                    SCurve::Ellipse(geom::Ellipse { frame, major: a, minor: b }),
                    (0.0, TAU),
                ),
            };
            let local = |t: f64| -> V<Dd> {
                if name == "line" {
                    return dd3([t, 0.0, 0.0]);
                }
                let (sn, cs) = Dd::of(t).sin_cos();
                [Dd::of(a) * cs, Dd::of(b) * sn, Dd::ZERO]
            };
            let mut rng = Rng::new(&format!("{name}{a}{b}{}", at.den));
            let mut ts: Vec<f64> = (0..300).map(|_| rng.within(range.0, range.1)).collect();
            ts.extend([0.0, FRAC_PI_2, PI, 1.5 * PI, TAU]);
            for t in ts {
                let here = || format!("{name} {a} {b} den {} t {t:e}", at.den);
                let x = at.point_dd(local(t));
                let to = if name == "line" { t / 1e3 } else { t };
                let id = format!("3 {name}: point");
                r.diff(&id, Who::Ours, off(mm(o.eval(to, 0).map_err(err)?.p), x), T_EVAL, "mm", here);
                r.diff(&id, Who::Springrep, off(s.eval(t).to_array(), x), T_EVAL, "mm", here);
            }
            // The evolute's cusps are where an ellipse's nearest point changes sides.
            let cusp = if a > 0.0 { (a * a - b * b) / a } else { 0.0 };
            let mut ps: Vec<P3> = (0..250).map(|_| rng.point([[-35.0; 3], [35.0; 3]], 0.0)).collect();
            ps.extend((0..100).map(|_| [rng.within(-30.0, 30.0), rng.within(-10.0, 10.0), 0.0]));
            for k in 0..=9 {
                let e = 10f64.powi(-k);
                ps.extend([[cusp + e, 0.0, 0.0], [cusp - e, 0.0, 0.0], [cusp, e, 0.0], [0.0, e, 0.0], [e, 0.0, 3.0]]);
            }
            // The smallest reproducer of S1: 3.66 mm away, answered as 10.77 mm.
            ps.extend([[0.0; 3], [10.0, 1e-17, 0.0]]);
            for l in ps {
                let p = at.point(l);
                let here = || format!("{name} {a} {b} den {} query local {l:?}", at.den);
                let q = at.local_dd(p);
                let x = match name {
                    "line" => (q[1] * q[1] + q[2] * q[2]).sqrt().f(),
                    "circle" => {
                        let d = (q[0] * q[0] + q[1] * q[1]).sqrt() - Dd::of(a);
                        (d * d + q[2] * q[2]).sqrt().f()
                    }
                    _ => ellipse_distance(a, b, q),
                };
                let id = format!("3 {name}: closest distance");
                let foot = o.invert(metres(p)).map_err(err)?;
                r.diff(&id, Who::Ours, foot.distance * 1e3 - x, T_LIN, "mm", here);
                let t = s.project(v3(p), range.0, range.1);
                // Within a rounding of the major axis, between the cusps.
                let axis = name == "ellipse" && q[1].f().abs() < 1e-9 && q[0].f().abs() < cusp;
                let id = if axis { format!("{id} beside the major axis [S1]") } else { id };
                r.diff(&id, Who::Springrep, dist(s.eval(t).to_array(), p) - x, T_LIN, "mm", here);
            }
        }
    }
    Ok(())
}

/// The distance from a local point to an ellipse. In the first quadrant the nearest point's
/// `(x a / (t + a^2), y b / (t + b^2))` lies on the unit circle for the largest root `t > -b^2`,
/// found by bisection in double-double; on the major axis inside the cusp it is the closed form.
fn ellipse_distance(a: f64, b: f64, q: V<Dd>) -> f64 {
    let (x, y) = (q[0].abs(), q[1].abs());
    let (da, db) = (Dd::of(a), Dd::of(b));
    let (a2, b2) = (da * da, db * db);
    let end = |cx: Dd, cy: Dd| {
        let (dx, dy) = (cx - x, cy - y);
        (dx * dx + dy * dy + q[2] * q[2]).sqrt().f()
    };
    let unit = |t: Dd| {
        let (u, v) = (x * da / (t + a2), y * db / (t + b2));
        (u * u + v * v - Dd::of(1.0)).f()
    };
    // Below this the bracket end is the axis case.
    if y.f() < 1e-25 {
        let c = x * da / (a2 - b2);
        return if a > b && c.f() < 1.0 { end(da * c, db * (Dd::of(1.0) - c * c).sqrt()) } else { end(da, Dd::ZERO) };
    }
    let (mut lo, mut hi) = (y * db * Dd::of(0.5) - b2, (x * da) + (y * db) + a2);
    if unit(lo) < 0.0 {
        lo = -b2;
    }
    for _ in 0..200 {
        let mid = (lo + hi) * Dd::of(0.5);
        if unit(mid) > 0.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let t = (lo + hi) * Dd::of(0.5);
    end(x * a2 / (t + a2), y * b2 / (t + b2))
}

fn splines() -> Vec<Spline> {
    let h = 0.5f64.sqrt();
    vec![
        Spline {
            name: "cubic, uneven and double knots",
            degree: 3,
            knots: vec![0.0, 0.0, 0.0, 0.0, 0.7, 1.0, 1.0, 2.5, 3.0, 3.0, 3.0, 3.0],
            ctrl: vec![
                [0.0, 0.0, 0.0],
                [8.0, 14.0, 3.0],
                [15.0, -9.0, 6.0],
                [22.0, 4.0, -5.0],
                [28.0, 18.0, 0.0],
                [35.0, 2.0, 9.0],
                [41.0, -6.0, 4.0],
                [50.0, 5.0, 1.0],
            ],
            weights: None,
        },
        Spline {
            name: "half circle, rational quadratic",
            degree: 2,
            knots: vec![0.0, 0.0, 0.0, 0.5, 0.5, 1.0, 1.0, 1.0],
            ctrl: vec![[20.0, 0.0, 0.0], [20.0, 20.0, 0.0], [0.0, 20.0, 0.0], [-20.0, 20.0, 0.0], [-20.0, 0.0, 0.0]],
            weights: Some(vec![1.0, h, 1.0, h, 1.0]),
        },
        Spline {
            name: "quintic, uneven weights",
            degree: 5,
            knots: vec![0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.4, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0],
            ctrl: vec![
                [-10.0, 3.0, 0.0],
                [-2.0, 19.0, 11.0],
                [9.0, -17.0, 4.0],
                [14.0, 21.0, -13.0],
                [23.0, -8.0, 2.0],
                [31.0, 6.0, 17.0],
                [38.0, 1.0, -3.0],
            ],
            weights: Some(vec![1.0, 0.4, 2.5, 1.0, 3.0, 0.7, 1.0]),
        },
    ]
}

/// B-spline surfaces; the last has a pole (one side collapsed to a point).
fn patches() -> Vec<Patch> {
    let h = 0.5f64.sqrt();
    let k2 = vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
    let mut wavy = Vec::new();
    let mut weights = Vec::new();
    for i in 0..6 {
        for j in 0..5 {
            let bump = f64::from((i * 7 + j * 11) % 9) - 4.0;
            wavy.push([f64::from(i) * 9.0 + 0.3 * bump, f64::from(j) * 8.0 - 0.2 * bump, 1.6 * bump]);
            weights.push(1.0 + f64::from((i * 5 + j * 3) % 7) * 0.25);
        }
    }
    let dome = |i: usize, j: usize| {
        let (lin, sq) = ([-1.0, 0.0, 1.0], [1.0, -1.0, 1.0]);
        [16.0 * lin[i], 16.0 * lin[j], 18.0 - 0.03 * 256.0 * (sq[i] + sq[j])]
    };
    // An eighth of a sphere, radius 13: rows of quarter circles, the last row its pole.
    let rows = [(13.0, 0.0, 1.0), (13.0, 13.0, h), (0.0, 13.0, 1.0)];
    let octant = |(rho, z, w): (f64, f64, f64)| [([rho, 0.0, z], w), ([rho, rho, z], w * h), ([0.0, rho, z], w)];
    let turned: Vec<(P3, f64)> = (0..3).flat_map(|j| rows.map(|row| octant(row)[j])).collect();
    vec![
        Patch {
            name: "biquadratic dome",
            degree: [2, 2],
            knots: [k2.clone(), k2.clone()],
            n: [3, 3],
            ctrl: (0..3).flat_map(|i| (0..3).map(move |j| dome(i, j))).collect(),
            weights: None,
        },
        Patch {
            name: "bicubic, uneven weights, inner knots",
            degree: [3, 3],
            knots: [
                vec![0.0, 0.0, 0.0, 0.0, 0.3, 0.8, 1.0, 1.0, 1.0, 1.0],
                vec![0.0, 0.0, 0.0, 0.0, 0.5, 1.0, 1.0, 1.0, 1.0],
            ],
            n: [6, 5],
            ctrl: wavy,
            weights: Some(weights),
        },
        Patch {
            name: "sphere octant with a pole",
            degree: [2, 2],
            knots: [k2.clone(), k2],
            n: [3, 3],
            ctrl: turned.iter().map(|x| x.0).collect(),
            weights: Some(turned.iter().map(|x| x.1).collect()),
        },
    ]
}

/// The best known distance even where our search does not certify it, and whether it did.
fn best<I: Copy>(x: Result<I, InvertError<I>>, d: impl Fn(I) -> f64) -> Res<(f64, bool)> {
    match x {
        Ok(i) => Ok((d(i), true)),
        Err(InvertError::NonConvergence { best }) => Ok((d(best), false)),
        Err(e) => Err(e.code().to_string()),
    }
}

pub fn spline_curves(r: &mut Report) -> Res<()> {
    let certified = "3 spline search: our closest point certified";
    for c in splines() {
        let o = NurbsCurve::new(NurbsCurveParts {
            degree: c.degree,
            knots: c.knots.clone(),
            ctrl: c.ctrl.iter().map(|&p| metres(p)).collect(),
            weights: c.weights.clone(),
            periodic: false,
        })
        .map_err(err)?;
        let ctrl = c.ctrl.iter().map(|&p| v3(p)).collect();
        let s = geom::NurbsCurve::new(c.degree, c.knots.clone(), ctrl, c.weights.clone()).map_err(err)?;
        let s = SCurve::Nurbs(Box::new(s));
        let [lo, hi] = c.domain();
        let mut rng = Rng::new(c.name);
        let mut ts: Vec<f64> = (0..400).map(|_| rng.within(lo, hi)).collect();
        ts.extend(c.knots.iter().copied());
        let mut ps: Vec<P3> = (0..120).map(|_| rng.point([[-25.0, -25.0, -20.0], [55.0, 25.0, 20.0]], 0.0)).collect();
        for (k, &t) in ts.iter().enumerate() {
            let x = c.at(t, Dd::of(t));
            let here = || format!("{} t {t:e}", c.name);
            r.diff("3 spline curve: point", Who::Ours, off(mm(o.eval(t, 0).map_err(err)?.p), x), T_EVAL, "mm", here);
            r.diff("3 spline curve: point", Who::Springrep, off(s.eval(t).to_array(), x), T_EVAL, "mm", here);
            if k % 10 == 0 {
                let e = 10f64.powi(-((k / 10) as i32 % 8));
                let x = x.map(|v| v.f());
                ps.extend([x, [x[0] + e, x[1] - e, x[2] + e]]);
            }
        }
        // The half circle's centre is as far from every point of it.
        let ties = [[0.0; 3], [1e-7, 0.0, 0.0], [0.0, -1e-9, 5.0]];
        ps.extend(ties);
        for p in ps {
            let here = || format!("{} query {p:?}", c.name);
            let x = c.distance(p);
            let id = "3 spline curve: closest distance";
            let (d, ok) = best(invert_curve(&o, metres(p)), |i| i.distance)?;
            // Where a whole curve of points ties, ours may decline to certify and gives a bound.
            if ok {
                r.diff(id, Who::Ours, d * 1e3 - x, T_LIN, "mm", here);
            } else if ties.contains(&p) {
                r.note(format!("{}: not certified by us (tie), best {:.1e} mm too far", here(), d * 1e3 - x));
            }
            r.yes(certified, Who::Ours, ok || ties.contains(&p), here);
            let t = s.project(v3(p), lo, hi);
            r.diff(id, Who::Springrep, dist(s.eval(t).to_array(), p) - x, T_LIN, "mm", here);
        }
    }
    Ok(())
}

pub fn spline_surfaces(r: &mut Report) -> Res<()> {
    let certified = "3 spline search: our closest point certified";
    for c in patches() {
        let o = NurbsSurface::new(NurbsSurfaceParts {
            degree_u: c.degree[0],
            degree_v: c.degree[1],
            knots_u: c.knots[0].clone(),
            knots_v: c.knots[1].clone(),
            n_u: c.n[0],
            n_v: c.n[1],
            ctrl: c.ctrl.iter().map(|&p| metres(p)).collect(),
            weights: c.weights.clone(),
            periodic_u: false,
            periodic_v: false,
        })
        .map_err(err)?;
        let ctrl = c.ctrl.iter().map(|&p| v3(p)).collect();
        let knots = (c.knots[0].clone(), c.knots[1].clone());
        let s = geom::NurbsSurface::new((c.degree[0], c.degree[1]), knots, (c.n[0], c.n[1]), ctrl, c.weights.clone())
            .map_err(err)?;
        let s = SSurface::Nurbs(Box::new(s));
        let mut rng = Rng::new(c.name);
        let mut uv: Vec<[f64; 2]> = (0..400).map(|_| [rng.within(0.0, 1.0), rng.within(0.0, 1.0)]).collect();
        uv.extend([0.0, 0.004, 0.3, 0.5, 0.8, 1.0].iter().flat_map(|&u| [0.0, 0.5, 1.0].map(|v| [u, v])));
        for k in 1..=9 {
            uv.extend([[0.37, 1.0 - 10f64.powi(-k)], [1.0 - 10f64.powi(-k), 0.61]]);
        }
        let mut lo_hi = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
        for p in &c.ctrl {
            for k in 0..3 {
                lo_hi[0][k] = lo_hi[0][k].min(p[k]);
                lo_hi[1][k] = lo_hi[1][k].max(p[k]);
            }
        }
        let mut ps: Vec<P3> = (0..60).map(|_| rng.point(lo_hi, 6.0)).collect();
        for (k, &[u, v]) in uv.iter().enumerate() {
            let x = c.at([u, v], [Dd::of(u), Dd::of(v)]);
            let here = || format!("{} u {u:e} v {v:e}", c.name);
            let id = "3 spline surface: point";
            r.diff(id, Who::Ours, off(mm(o.eval(u, v, 0).map_err(err)?.p), x), T_EVAL, "mm", here);
            r.diff(id, Who::Springrep, off(s.eval(u, v).to_array(), x), T_EVAL, "mm", here);
            // Beside a pole S_u shrinks to nothing as a difference of terms as large as the control
            // points, so any evaluation in doubles loses `eps |P| / |S_u|` of the direction: the
            // tolerance is 64 of those there, T_ANG elsewhere.
            let pole = c.name.contains("pole") && v > 1.0 - 1e-5;
            let tol = if pole { 64.0 * f64::EPSILON / (1.0 - v) } else { T_ANG };
            if let (Some(n), false) = (c.normal(u, v), pole && v == 1.0) {
                let id = if pole {
                    "3 spline surface: normal beside a pole, in units of its rounding limit"
                } else {
                    "3 spline surface: normal"
                };
                let m = o.normal(u, v).map_err(err)?.unwrap_or([f64::NAN; 3]);
                let (scale, unit) = if pole { (tol, "limits") } else { (1.0, "rad") };
                r.diff(id, Who::Ours, angle(m, n) / scale, tol / scale, unit, here);
                r.diff(id, Who::Springrep, angle(s.normal(u, v).to_array(), n) / scale, tol / scale, unit, here);
            } else {
                // Only the octant's pole: S_u x S_v vanishes, the surface's normal is +z.
                let none = o.normal(u, v).map_err(err)?;
                r.yes("3 spline surface: no normal claimed at a pole [O4]", Who::Ours, none.is_none(), || {
                    format!("{}: {none:?}", here())
                });
                r.diff(
                    "3 spline surface: normal at a pole",
                    Who::Springrep,
                    angle(s.normal(u, v).to_array(), [0.0, 0.0, 1.0]),
                    T_ANG,
                    "rad",
                    here,
                );
            }
            if k % 12 == 0 {
                let e = 10f64.powi(-((k / 12) as i32 % 8));
                let x = x.map(|v| v.f());
                ps.extend([x, [x[0] + e, x[1] - e, x[2] + e]]);
            }
        }
        // The octant's centre, and the dome's focal point, where many feet tie or nearly do.
        let ties = [[0.0; 3], [1e-7, 1e-7, 0.0], [0.0, 0.0, 18.0 - 1.0 / 0.06], [1e-6, 0.0, 1.0]];
        ps.extend(ties);
        for p in ps {
            let here = || format!("{} query {p:?}", c.name);
            let x = c.distance(p);
            let id = "3 spline surface: closest distance";
            let (d, ok) = best(invert_surface(&o, metres(p)), |i| i.distance)?;
            // As for curves; at a pole every value of one parameter ties too.
            let tie = ties.contains(&p) || (c.name.contains("pole") && dist(p, [0.0, 0.0, 13.0]) < 1e-6);
            if ok {
                r.diff(id, Who::Ours, d * 1e3 - x, T_LIN, "mm", here);
            } else if tie {
                r.note(format!("{}: not certified by us (tie), best {:.1e} mm too far", here(), d * 1e3 - x));
            }
            r.yes(certified, Who::Ours, ok || tie, here);
            let t = s.project(v3(p));
            r.diff(id, Who::Springrep, dist(s.eval(t.x, t.y).to_array(), p) - x, T_LIN, "mm", here);
        }
    }
    Ok(())
}
