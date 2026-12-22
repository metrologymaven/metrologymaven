//! Checks 3 (whole bodies: signed distance and rays) and 4 (tessellation).

use std::f64::consts::{FRAC_PI_2, PI};

use fid_geo_cad::{
    derive_pcurves, mesh_face, tessellate_edges, validate, Body, EdgeTessParams, FaceMeshParams, Sense, VertexRef,
    DEFAULT_TOL_M,
};
use fid_geo_dist::{BodyTarget, HitSign, Projection, ProjectionHit, ProjectionOptions, ProjectionTarget, SignStatus};
use fid_geo_types::FrameRef;
use fid_io_cad_export::stepw::Unit;
use springrep::{
    distance::Nearest,
    mesh::{self, MeshOptions},
    rays::{Rays, Side},
    step,
    topo::{Brep, FaceId},
};

use crate::{
    err,
    parts::{
        metres,
        torus::{holds, torus_face, Rect},
        turns, v3, Part, Shape, IDENTITY, P3, SKEW,
    },
    report::{dist, Report, Rng, Who, T_FACE, T_LIN},
    stepx::{compose, Refer},
    Res,
};

fn mm(p: P3) -> P3 {
    p.map(|x| x * 1000.0)
}

fn target(b: &Body) -> Res<BodyTarget<'_>> {
    BodyTarget::new(b, FrameRef::from_bytes([7; 16])).map_err(err)
}

fn project(t: &BodyTarget<'_>, p: P3, along: Option<P3>) -> Res<Option<ProjectionHit>> {
    let o = ProjectionOptions { direction: along, ..ProjectionOptions::default() };
    let r = match along {
        None => t.project(metres(p), &o),
        Some(d) => t.project_along(metres(p), d, &o),
    };
    match r.map_err(|e| e.code().to_string())? {
        Projection::Hit(h) => Ok(Some(h)),
        Projection::NoHit => Ok(None),
    }
}

/// The body springrep reads from our geometry, and its face for each of ours.
fn read_back(part: &Part, o: &crate::parts::Ours) -> Res<(Brep, Vec<FaceId>)> {
    let c = compose(o, Unit::Mm, Refer::Basis)?;
    let i = step::read(&c.bytes, "x").map_err(|e| format!("{}: {e}", part.label()))?;
    let faces = c
        .faces
        .iter()
        .map(|n| {
            let at = i.face_sources.iter().position(|s| s == n);
            at.and_then(|k| i.brep.face_ids().nth(k)).ok_or_else(|| "face not read".to_string())
        })
        .collect::<Res<_>>()?;
    Ok((i.brep, faces))
}

pub fn signed_distance(r: &mut Report, part: &Part) -> Res<()> {
    let o = part.body()?;
    let t = target(&o.body)?;
    let own = part.springrep()?;
    let (read, _) = read_back(part, &o)?;
    let bodies = [("built by springrep", &own), ("read from our geometry", &read)];
    let search: Vec<_> = bodies
        .iter()
        .map(|(n, b)| Ok((*n, Nearest::boundary(b).map_err(err)?, Rays::new(b).map_err(err)?)))
        .collect::<Res<_>>()?;
    let mut rng = Rng::new(&part.label());
    let bx = part.local_box();
    let mut ps: Vec<P3> = (0..120).map(|_| rng.point(bx, 8.0)).collect();
    ps.extend((0..60).map(|_| rng.point(bx, -0.5)));
    // On and near every edge and vertex: a tenth of a millimetre down to nothing.
    let mut marks: Vec<P3> = o.body.vertices().iter().map(|v| v.point()).collect();
    for e in o.body.edges() {
        let [a, b] = e.param_range();
        let c = e.curve().ok_or("no curve")?;
        for k in [0.0, 0.31, 0.5] {
            let x = a + (b - a) * k;
            let p = match (c.as_analytic(), c.as_nurbs()) {
                (Some(c), _) => fid_geo_nurbs::Curve::eval(c, x, 0).map_err(err)?.p,
                (_, Some(c)) => fid_geo_nurbs::Curve::eval(c, x, 0).map_err(err)?.p,
                _ => return Err("curve".into()),
            };
            marks.push(p);
        }
    }
    for (k, m) in marks.iter().enumerate() {
        let l = part.at.local_dd(mm(*m)).map(|x| x.hi);
        let e = [0.1, 1e-3, 1e-5, 1e-7][k % 4];
        ps.push(l);
        ps.push([l[0] + rng.within(-e, e), l[1] + rng.within(-e, e), l[2] + rng.within(-e, e)]);
    }
    // Centres and axes, where many feet tie.
    let mid = [0, 1, 2].map(|k| 0.5 * (bx[0][k] + bx[1][k]));
    ps.extend([mid, [0.0, 0.0, mid[2]], [0.0, 0.0, bx[1][2]], [0.0, 0.0, bx[1][2] + 3.0], [0.0; 3]]);
    for l in ps {
        let p = part.at.point(l);
        let x = part.sdf(l);
        let here = || format!("{} query local {l:?}", part.label());
        match project(&t, p, None) {
            Ok(Some(h)) => {
                // Our trim tolerance is 1e-8 m; nearer than that to the skin is a finding of its own.
                let tag = if x.abs() < 1e-5 { " within 1e-5 mm of it" } else { "" };
                let id = format!("3 body: distance to the boundary{tag}");
                r.diff(&id, Who::Ours, h.distance * 1e3 - x.abs(), T_FACE, "mm", here);
                let sign = match h.sign {
                    HitSign::Cad(SignStatus::Outside) => Some(false),
                    HitSign::Cad(SignStatus::Inside) => Some(true),
                    _ => None,
                };
                if let (Some(inside), true) = (sign, x.abs() > T_FACE) {
                    let id = format!("3 body: inside or outside, where stated{tag}");
                    r.yes(&id, Who::Ours, inside == (x < 0.0), here);
                }
                if x.abs() > 1e-3 {
                    let tag = if part.beyond_apex(l) { " beyond a cone's apex [O10]" } else { tag };
                    r.yes(
                        &format!("3 body: sign stated 1e-3 mm or more from the boundary{tag}"),
                        Who::Ours,
                        sign.is_some(),
                        || format!("{} {:?}", here(), h.sign),
                    );
                }
            }
            other => {
                let tag = match part.shape {
                    Shape::Round(..) if x.abs() < 1e-5 => " beside a sphere's pole",
                    Shape::Dome(..) => " beside a trimmed B-spline [O9]",
                    _ => "",
                };
                let id = format!("3 body: distance to the boundary{tag}");
                r.refused(&id, Who::Ours, T_FACE, "mm", || format!("{} {:?}", here(), other.as_ref().err()));
            }
        }
        for (name, near, rays) in &search {
            let here = || format!("{} ({name}) query local {l:?}", part.label());
            let id = "3 body: distance to the boundary";
            match near.to(v3(p)) {
                Ok(c) => r.diff(id, Who::Springrep, c.distance - x.abs(), T_FACE, "mm", here),
                Err(e) => r.diff(id, Who::Springrep, f64::NAN, T_FACE, "mm", || format!("{} {e}", here())),
            }
            if x.abs() > T_FACE {
                let id = "3 body: inside or outside, where stated";
                let want = if x < 0.0 { Side::Inside } else { Side::Outside };
                r.yes(id, Who::Springrep, rays.side(v3(p)) == want, || format!("{} {:?}", here(), rays.side(v3(p))));
            }
        }
    }
    Ok(())
}

/// Seeded rays: every springrep crossing on the exact boundary, an even number of them, and the
/// nearest one where our directional projection puts it.
pub fn rays(r: &mut Report, part: &Part) -> Res<()> {
    let o = part.body()?;
    let t = target(&o.body)?;
    let own = part.springrep()?;
    let cast = Rays::new(&own).map_err(err)?;
    let mut rng = Rng::new(&format!("rays {}", part.label()));
    let bx = part.local_box();
    let mut refused = 0;
    for _ in 0..60 {
        let (l, m) = (rng.point(bx, 5.0), rng.point(bx, 0.0));
        let (p, q) = (part.at.point(l), part.at.point(m));
        let d = [q[0] - p[0], q[1] - p[1], q[2] - p[2]];
        let n = dist(p, q);
        let d = d.map(|x| x / n);
        let here = || format!("{} from local {l:?} towards {m:?}", part.label());
        let hits = cast.cast(v3(p), v3(d), (-500.0, 500.0)).map_err(err)?;
        r.yes("3 rays: springrep finds an even number of crossings", Who::Springrep, hits.len() % 2 == 0, here);
        let mut first = f64::INFINITY;
        for h in &hits {
            let on = part.sdf(part.at.local_dd(h.point.to_array()).map(|x| x.hi));
            r.diff("3 rays: crossings on the exact boundary", Who::Springrep, on, T_FACE, "mm", here);
            first = first.min(h.t.abs());
        }
        match project(&t, p, Some(d)) {
            Ok(Some(h)) => {
                let on = part.sdf(part.at.local_dd(mm(h.foot)).map(|x| x.hi));
                r.diff("3 rays: crossings on the exact boundary", Who::Ours, on, T_FACE, "mm", here);
                // A slanting crossing moves along the ray by the offset over the sine of incidence;
                // 1e-2 is shallower than any of these seeded rays meets.
                r.diff("3 rays: nearest crossing", Who::Between, h.distance * 1e3 - first, T_FACE * 1e2, "mm", here);
            }
            Ok(None) => r.yes("3 rays: both hit or both miss", Who::Between, hits.is_empty(), here),
            Err(e) if e == "along_unsupported" => refused += 1,
            Err(e) => r.refused("3 rays: our projection along a direction answers", Who::Ours, 0.0, "", || {
                format!("{} {e}", here())
            }),
        }
    }
    if refused > 0 {
        r.note(format!(
            "{}: {refused} of 60 rays refused by us as along_unsupported (torus or B-spline face)",
            part.label()
        ));
    }
    Ok(())
}

/// Queries all round the dome: a refusal here means our search for a minimum inside the B-spline
/// patch did not finish, though the nearest point is on its edge or on another face.
pub fn beside_the_dome(r: &mut Report) -> Res<()> {
    let id = "3 body: distance to the boundary beside a trimmed B-spline [O9]";
    for part in crate::parts::catalogue().iter().filter(|p| matches!(p.shape, Shape::Dome(..))) {
        let o = part.body()?;
        let t = target(&o.body)?;
        let mut rng = Rng::new("dome");
        for _ in 0..600 {
            let l = rng.point(part.local_box(), 5.0);
            let x = part.sdf(l).abs();
            let here = || format!("{} query local {l:?}, exact {x}", part.label());
            match project(&t, part.at.point(l), None) {
                Ok(Some(h)) => r.diff(id, Who::Ours, h.distance * 1e3 - x, T_FACE, "mm", here),
                e => r.refused(id, Who::Ours, T_FACE, "mm", || format!("{} {:?}", here(), e.as_ref().err())),
            }
        }
    }
    Ok(())
}

/// Sound bodies in many orientations: our signed distance and our validator, which both read
/// parameter curves derived from the 3D edges, so their corners carry rounding noise.
pub fn turned_bodies(r: &mut Report) -> Res<()> {
    let shapes = [
        ("drilled plate", Shape::Plate(60.0, 40.0, 8.0, 22.0, 17.0, 6.0)),
        ("cylinder", Shape::Cylinder(12.5, 30.0)),
        ("box", Shape::Box(40.0, 25.0, 10.0)),
    ];
    for (name, shape) in shapes {
        let mut rng = Rng::new(name);
        for k in 0..30i32 {
            // The first once turned the hole's wall inside out: x and z reversed about a turn of cosine 9/41.
            let q = if k == 0 { [0, 0, 5, 4] } else { [k % 5, 1 + k % 3, k % 7 - 3, 1 + k / 6] };
            let part = Part { name, shape, at: crate::parts::Place::turned(q) };
            let o = part.body()?;
            let v = validate(&o.body, 1e-9, None).map_err(err)?;
            r.yes("1 our validator finds no defect in a sound body", Who::Ours, v.defects.is_empty(), || {
                format!("{name} turned by {q:?}: {:?}", v.defects.first())
            });
            let t = target(&o.body)?;
            for i in 0..20 {
                // First inside the drilled hole, 2 mm off its axis: 4 mm from its wall, off its seam.
                let l = if i == 0 { [20.0, 17.0, 4.0] } else { rng.point(part.local_box(), 5.0) };
                let x = part.sdf(l);
                let got = project(&t, part.at.point(l), None);
                let id = "3 turned bodies: distance to the boundary";
                let here = || format!("{name} turned by {q:?} query local {l:?}, exact {}", x.abs());
                match got {
                    Ok(Some(h)) => r.diff(id, Who::Ours, h.distance * 1e3 - x.abs(), T_FACE, "mm", here),
                    e => r.refused(id, Who::Ours, T_FACE, "mm", || format!("{} {:?}", here(), e.as_ref().err())),
                }
            }
        }
    }
    Ok(())
}

/// Pointed cones down to a tenth of a degree, whose other nappe is as near as the apex to a query
/// above it, and pins whose ball end has a surface axis of its own, so that its seam is no
/// meridian of it. Half of the queries lie on the part's axis.
pub fn flat_cones_and_ball_ends(r: &mut Report) -> Res<()> {
    let mut rng = Rng::new("flat cones and ball ends");
    for k in 0..72i32 {
        let shape = match k % 4 {
            0 => Shape::Cone(10.0, 0.0, 10.0 * [0.1f64, 1.0, 5.0][k as usize / 4 % 3].to_radians().tan()),
            // The ball's poles on its rim.
            1 => Shape::Pin(5.0, 12.0, FRAC_PI_2, rng.within(0.0, 6.0)),
            _ => Shape::Pin(5.0, 12.0, rng.within(0.1, 3.0), rng.within(0.0, 6.0)),
        };
        let part =
            Part { name: "part", shape, at: crate::parts::Place::turned([k % 5, 1 + k % 3, k % 7 - 3, 1 + k / 6]) };
        let top = part.local_box()[1][2];
        let mut points = Vec::new();
        for i in 0..30 {
            points.push(if i % 3 == 0 {
                // From 0.1 um to 10 mm above the tip, and as far below it as the part goes.
                let by = 10f64.powf(rng.within(-4.0, 1.0));
                [0.0, 0.0, if i % 6 == 0 || by > 0.9 * top { top + by } else { top - by }]
            } else if i % 3 == 1 {
                // In the half plane of the seam, about the tip: the foot lies on the seam.
                [rng.within(0.0, 8.0), 0.0, top + rng.within(-5.0, 5.0)]
            } else {
                rng.point(part.local_box(), 5.0)
            });
        }
        beside_springrep(r, &part, "flat cones and ball ends", &points)?;
    }
    Ok(())
}

/// Our distance and side and springrep's at points of the part's own frame, against the exact ones.
fn beside_springrep(r: &mut Report, part: &Part, name: &str, points: &[P3]) -> Res<()> {
    let o = part.body()?;
    let t = target(&o.body)?;
    let own = part.springrep()?;
    let (near, rays) = (Nearest::boundary(&own).map_err(err)?, Rays::new(&own).map_err(err)?);
    let (dist_id, side_id) = (format!("3 {name}: distance"), format!("3 {name}: inside or outside, where stated"));
    for &l in points {
        let (p, x) = (part.at.point(l), part.sdf(l));
        let here = || format!("{:?}, {:?}, query local {l:?}, exact {x}", part.shape, part.at);
        match project(&t, p, None) {
            Ok(Some(h)) => {
                r.diff(&dist_id, Who::Ours, h.distance * 1e3 - x.abs(), T_FACE, "mm", here);
                let sign = match h.sign {
                    HitSign::Cad(SignStatus::Outside) => Some(false),
                    HitSign::Cad(SignStatus::Inside) => Some(true),
                    _ => None,
                };
                if let (Some(inside), true) = (sign, x.abs() > T_FACE) {
                    r.yes(&side_id, Who::Ours, inside == (x < 0.0), here);
                }
            }
            e => r.refused(&dist_id, Who::Ours, T_FACE, "mm", || format!("{} {:?}", here(), e.as_ref().err())),
        }
        match near.to(v3(p)) {
            Ok(c) => r.diff(&dist_id, Who::Springrep, c.distance - x.abs(), T_FACE, "mm", here),
            Err(e) => r.diff(&dist_id, Who::Springrep, f64::NAN, T_FACE, "mm", || format!("{} {e}", here())),
        }
        if x.abs() > T_FACE {
            let want = if x < 0.0 { Side::Inside } else { Side::Outside };
            r.yes(&side_id, Who::Springrep, rays.side(v3(p)) == want, here);
        }
    }
    Ok(())
}

/// Balls, ball ends and half cones whose edges run through the poles of their surfaces or end
/// there, unturned and with round angles, as CAD systems write them. Random placements miss the
/// exact ties that these have.
pub fn special_positions(r: &mut Report) -> Res<()> {
    let angles = [0.0, PI / 6.0, FRAC_PI_2, PI];
    let mut shapes = vec![
        Shape::HalfCone(5.0, 9.0),
        Shape::Slit(17.0, -1.0, 2.0),
        // Through both poles.
        Shape::Slit(17.0, -2.0, 2.0),
        Shape::Slit(17.0, -PI, FRAC_PI_2),
        Shape::Pin(530.0, 600.0, PI / 6.0, 0.0),
    ];
    // Cut beside a pole: a circle 1e-4 mm from it and more, and one round it.
    for miss in [0.0, 1e-4, 1e-2] {
        shapes.push(Shape::Cut(17.0, miss, FRAC_PI_2, 0.0));
        shapes.push(Shape::Cut(17.0, 17.0 * (PI / 6.0).cos() + miss, PI / 6.0, 0.0));
    }
    shapes.push(Shape::Cut(17.0, 16.99, 0.0, 0.0));
    for tilt in angles {
        for lean in angles {
            shapes.extend([Shape::Ball(17.0, tilt, lean), Shape::Pin(5.0, 12.0, tilt, lean)]);
        }
    }
    let mut rng = Rng::new("special positions");
    for shape in shapes {
        // Turned, too: rounding then decides the ties.
        for at in [IDENTITY, SKEW].into_iter().chain(turns(4)) {
            let part = Part { name: "part", shape, at };
            let mut points = vec![[-0.811, 0.743, 8.9325]];
            for i in 0..15 {
                let l = rng.point(part.local_box(), 5.0);
                // Every third one in the plane of the edges.
                points.push(if i % 3 == 0 { [l[0], 0.0, l[2]] } else { l });
            }
            beside_springrep(r, &part, "special positions", &points)?;
        }
    }
    Ok(())
}

/// A torus face with a window and no seam. Where the nearest point of the whole torus is not in the
/// window, it is also the nearest point of the face.
pub fn torus_window(r: &mut Report) -> Res<()> {
    let id = "3 torus with a window: distance to the face";
    let window = [Rect::new([0.5, 0.9], [-0.4, 0.4], true)];
    let mut rng = Rng::new("window");
    for at in [IDENTITY, SKEW] {
        let whole = Part { name: "torus", shape: Shape::Torus(30.0, 10.0), at };
        let own = whole.springrep()?;
        let near = Nearest::boundary(&own).map_err(err)?;
        for sense in [Sense::Same, Sense::Reversed] {
            let body = torus_face(at, 30.0, 10.0, sense, &window, false)?;
            let t = target(&body)?;
            for i in 0..100 {
                let l = if i == 0 { [-45.0, 0.0, 0.0] } else { rng.point(whole.local_box(), 5.0) };
                let uv = [l[1].atan2(l[0]), l[2].atan2(l[0].hypot(l[1]) - 30.0)];
                if !holds(&window, uv) {
                    continue;
                }
                let (p, x) = (at.point(l), whole.sdf(l).abs());
                let here = || format!("{sense:?} query local {l:?}, exact {x}");
                match project(&t, p, None) {
                    Ok(Some(h)) => r.diff(id, Who::Ours, h.distance * 1e3 - x, T_FACE, "mm", here),
                    e => r.refused(id, Who::Ours, T_FACE, "mm", || format!("{} {:?}", here(), e.as_ref().err())),
                }
                let c = near.to(v3(p)).map_err(err)?;
                r.diff(id, Who::Springrep, c.distance - x, T_FACE, "mm", here);
            }
        }
    }
    Ok(())
}

/// Rays that nearly touch a round face at offset `d = r (1 -+ e)`. The half chord is
/// `sqrt(r^2 - d^2)`; its error is the offset error over the sine of incidence, so the difference
/// is compared after multiplying by that sine. springrep calls a sine under 1e-6 tangent, so the
/// ladder stops at `e = 1e-11` (sine 4.5e-6).
pub fn grazing(r: &mut Report) -> Res<()> {
    let bodies = [
        ("sphere", Shape::Sphere(17.0), 17.0, [0.0, 0.0, 0.0]),
        ("cylinder", Shape::Cylinder(12.5, 30.0), 12.5, [0.0, 0.0, 11.0]),
    ];
    for (name, shape, rad, c) in bodies {
        for at in [IDENTITY, SKEW] {
            let part = Part { name, shape, at };
            let o = part.body()?;
            let t = target(&o.body)?;
            let own = part.springrep()?;
            let cast = Rays::new(&own).map_err(err)?;
            for turn in [0.0f64, 0.7, 2.9] {
                let (s, k) = turn.sin_cos();
                for e in (1..=11).map(|k| 10f64.powi(-k)) {
                    for inside in [true, false] {
                        let d = rad * if inside { 1.0 - e } else { 1.0 + e };
                        let start = [c[0] + d * k + 40.0 * s, c[1] + d * s - 40.0 * k, c[2]];
                        let (p, dir) = (part.at.point(start), part.at.dir([-s, k, 0.0]));
                        // The offset as rounded, exactly.
                        let (l, u) = (part.at.local_dd(p).map(|x| x.hi), [-s, k]);
                        let d = (l[0] * u[1] - l[1] * u[0]).abs();
                        let half = ((rad - d) * (rad + d)).max(0.0).sqrt();
                        let here = || {
                            format!("{} turn {turn} offset r(1{}{e:e})", part.label(), if inside { "-" } else { "+" })
                        };
                        let hits = cast.cast(v3(p), v3(dir), (0.0, 80.0)).map_err(err)?;
                        let want = if inside { 2 } else { 0 };
                        let id = "3 grazing rays: number of crossings";
                        // springrep may call a ray within its linear tolerance of the surface a touch.
                        if rad * e > T_LIN {
                            r.yes(id, Who::Springrep, hits.len() == want, || {
                                format!("{}: {} found", here(), hits.len())
                            });
                        }
                        let near = match project(&t, p, Some(dir)) {
                            Ok(h) => {
                                r.yes(id, Who::Ours, h.is_some() == inside, here);
                                h.map(|h| h.distance * 1e3)
                            }
                            Err(x) => {
                                let id = "3 rays: our projection along a direction answers";
                                r.refused(id, Who::Ours, 0.0, "", || format!("{}: {x}", here()));
                                None
                            }
                        };
                        if !inside {
                            continue;
                        }
                        let id = "3 grazing rays: crossing, times the sine of incidence";
                        let along = -(l[0] * u[0] + l[1] * u[1]);
                        let sine = half / rad;
                        if let Some(n) = near {
                            r.diff(id, Who::Ours, (n - (along - half)) * sine, T_LIN, "mm", here);
                        }
                        if let [a, b] = hits.as_slice() {
                            r.diff(id, Who::Springrep, (a.t - (along - half)) * sine, T_LIN, "mm", here);
                            r.diff(id, Who::Springrep, (b.t - (along + half)) * sine, T_LIN, "mm", here);
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// The chord we ask both meshers for, mm.
const CHORD: f64 = 0.01;

/// Points of a triangle on a grid, corners excluded.
fn samples(t: [P3; 3]) -> Vec<P3> {
    let n = 4;
    let mut out = Vec::new();
    for i in 0..=n {
        for j in 0..=n - i {
            if [i, j, n - i - j].contains(&n) {
                continue;
            }
            let w = [i, j, n - i - j].map(|x| f64::from(x) / f64::from(n));
            out.push([0, 1, 2].map(|k| w[0] * t[0][k] + w[1] * t[1][k] + w[2] * t[2][k]));
        }
    }
    out
}

fn six_volumes(t: [P3; 3]) -> f64 {
    let [a, b, c] = t;
    a[0] * (b[1] * c[2] - b[2] * c[1]) + a[1] * (b[2] * c[0] - b[0] * c[2]) + a[2] * (b[0] * c[1] - b[1] * c[0])
}

/// Meshes of solids with faces that no polygon of the parameter chart bounds.
pub fn cut_open(r: &mut Report) -> Res<()> {
    let shapes = [
        Shape::Cut(17.0, 9.0, 0.2, 0.4),
        Shape::Cut(17.0, -12.0, FRAC_PI_2, 0.0),
        Shape::Cut(17.0, 0.0, FRAC_PI_2, 0.0),
        Shape::HalfCone(9.0, 14.0),
        Shape::Pin(5.0, 12.0, 0.3, 0.0),
    ];
    for shape in shapes {
        for at in [IDENTITY, SKEW] {
            tessellation(r, &Part { name: "part", shape, at })?;
        }
    }
    Ok(())
}

pub fn tessellation(r: &mut Report, part: &Part) -> Res<()> {
    let label = part.label();
    let o = part.body()?;
    let (read, faces) = read_back(part, &o)?;
    let pc = derive_pcurves(&o.body, DEFAULT_TOL_M).map_err(err)?;
    let et = tessellate_edges(&o.body, &pc, &EdgeTessParams::new(CHORD / 1e3, 0.2).map_err(err)?).map_err(err)?;
    let points: Vec<P3> = et.points.iter().map(|&p| mm(p)).collect();
    // Edges: every chord's points against the two faces' exact surfaces and the exact boundary.
    for e in &et.edges {
        for w in e.vertex_ix.windows(2) {
            let (a, b) = (points[w[0] as usize], points[w[1] as usize]);
            for k in 1..8 {
                let s = f64::from(k) / 8.0;
                let p = [0, 1, 2].map(|i| a[i] + s * (b[i] - a[i]));
                let d = part.sdf(part.at.local_dd(p).map(|x| x.hi)).abs();
                r.diff("4 our edge chords within the chord asked for", Who::Ours, d, CHORD, "mm", || label.clone());
            }
        }
    }
    let mut volume = 0.0;
    let mut missing = Vec::new();
    let mut worst = 0.0f64;
    let mut sides: std::collections::BTreeMap<(u64, u64), i64> = Default::default();
    let params = FaceMeshParams::new(CHORD / 1e3).map_err(err)?;
    for &ix in o.body.shells().iter().flat_map(|s| s.faces()) {
        let k = ix.index();
        let m = match mesh_face(&o.body, &pc, &et, ix, &params) {
            Ok(m) => m,
            Err(e) => {
                missing.push(e.reason.code());
                continue;
            }
        };
        let theirs = &read.face(faces[k]).surface;
        let surface = o.body.faces()[k].surface();
        let deviation = |p: P3| -> Res<(f64, f64)> {
            let q = theirs.project(v3(p));
            let spr = dist(theirs.eval(q.x, q.y).to_array(), p);
            let own = match (surface.as_analytic(), surface.as_nurbs()) {
                (Some(s), _) => s.invert(metres(p)).map_err(err)?.distance,
                (_, Some(s)) => fid_geo_nurbs::invert_surface(s, metres(p)).map_err(err)?.distance,
                _ => return Err("surface".into()),
            };
            Ok((spr, own * 1e3))
        };
        let xyz: Vec<P3> = m
            .verts()
            .iter()
            .map(|v| match *v {
                VertexRef::Boundary { index, .. } => points[index as usize],
                VertexRef::Interior { xyz, .. } => mm(xyz),
            })
            .collect();
        for p in &xyz {
            let (s, _) = deviation(*p)?;
            r.diff("4 our mesh vertices on springrep's surface", Who::Between, s, T_FACE, "mm", || label.clone());
        }
        // Sample a large mesh evenly instead of whole.
        let step = (m.tris().len() / 400).max(1);
        for (i, t) in m.tris().iter().enumerate() {
            let c = t.map(|v| xyz[v as usize]);
            volume += six_volumes(c) / 6.0;
            for e in 0..3 {
                if let (VertexRef::Boundary { index: a, .. }, VertexRef::Boundary { index: b, .. }) =
                    (m.verts()[t[e] as usize], m.verts()[t[(e + 1) % 3] as usize])
                {
                    *sides.entry((a.min(b), a.max(b))).or_default() += if a < b { 1 } else { -1 };
                }
            }
            if i % step != 0 {
                continue;
            }
            for p in samples(c) {
                let (s, own) = deviation(p)?;
                worst = worst.max(s);
                r.diff("4 our mesh's deviation, measured by each kernel", Who::Between, s - own, T_LIN, "mm", || {
                    label.clone()
                });
            }
        }
    }
    if missing.is_empty() {
        r.yes("4 our mesher meshes every face", Who::Ours, true, || label.clone());
        let open = sides.values().filter(|&&n| n != 0).count();
        r.yes("4 our face meshes close along every edge", Who::Ours, open == 0, || {
            format!("{label}: {open} open sides")
        });
        // Seeds a chord's length apart each way leave the diagonals at most two chords deep.
        let exact = part.exact();
        r.diff(
            "4 our mesh encloses the volume",
            Who::Ours,
            (volume - exact.volume).abs() / exact.area,
            2.0 * CHORD,
            "mm",
            || label.clone(),
        );
        let rel = volume / exact.volume - 1.0;
        r.note(format!("{label}: our mesh at chord {CHORD} mm deviates {worst:.2e} mm inside faces (no bound promised), volume off by {rel:.1e}"));
    } else {
        r.refused("4 our mesher meshes every face", Who::Ours, 0.0, "", || {
            format!("{label}: refused {} of {}: {missing:?}", missing.len(), faces.len())
        });
    }
    // springrep's mesh of its own body, which does promise the chord.
    let own = part.springrep()?;
    let m = mesh::tessellate(&own, &MeshOptions::within(CHORD)).map_err(err)?;
    let step = (m.triangles.len() / 2000).max(1);
    for t in m.triangles.iter().step_by(step) {
        for p in samples(t.map(|v| m.positions[v as usize].to_array())) {
            let d = part.sdf(part.at.local_dd(p).map(|x| x.hi)).abs();
            r.diff("4 springrep's mesh within the chord asked for [S2]", Who::Springrep, d, CHORD, "mm", || {
                label.clone()
            });
        }
    }
    for s in own.solid_ids() {
        let ok = mesh::report(&own, &m, s).watertight();
        r.yes("4 springrep's mesh is watertight", Who::Springrep, ok, || label.clone());
    }
    Ok(())
}
