//! Checks 1 and 3 on a torus whose own seams a notch cuts away in part. No trimming of ours takes part in the
//! reference: closed form decides, and springrep answers for a body that it builds itself.

use std::f64::consts::TAU;

use fid_geo_cad::{classify_uv, derive_pcurves, TrimClass, TrimIndex, DEFAULT_TOL_M};
use fid_geo_dist::{HitSign, SignStatus};
use fid_io_cad_export::stepw::Unit;
use springrep::{
    boolean,
    distance::Nearest,
    math::{Frame as SFrame, Vec2},
    measure, primitive,
    profile::{NamedSegment, Profile, ProfileLoop, Segment},
    rays::{Rays, Side},
    step, sweep,
    topo::Brep,
};

use crate::{
    err,
    parts::{
        notch::{notches, torus_of, Notch, FACES},
        v3, Ours, Place, Span, IDENTITY, P3, SKEW,
    },
    report::{Report, Rng, Who, T_FACE, T_REL},
    solid::{project, target},
    stepx::{compose, counts, Refer},
    Res,
};

/// The share of the torus that a grid of `GRID` by `GRID` midpoints gives to the face may differ from the exact one
/// by a cell's width along each side of the window: 1/400 of the turn in u, and in v 1/400 weighted by
/// at most `(big + small) / big = 4/3`. Together under 0.6 %.
const GRID: u32 = 400;
const T_SHARE: f64 = 0.006;

/// Springrep's own part: its torus less a rectangle that it turns about the axis.
fn own(n: &Notch, at: Place) -> Res<Brep> {
    let f = at.frame()?;
    let ring = primitive::torus(&f, n.big, n.small, "p").map_err(err)?;
    let (r, m) = (n.small, n.big);
    let (lo, hi) = if n.top {
        (Vec2::new(m - 1.5 * r, r * n.v.sin()), Vec2::new(m + 1.5 * r, 1.5 * r))
    } else {
        (Vec2::new(m + r * n.v.cos(), -1.5 * r), Vec2::new(m + 1.5 * r, 1.5 * r))
    };
    let c = [lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y)];
    let side = |k: usize| NamedSegment::new(Segment::Line { a: c[k], b: c[(k + 1) % 4] }, format!("s{k}"));
    let profile = Profile { loops: vec![ProfileLoop { segments: (0..4).map(side).collect() }] };
    // The sketch plane at the azimuth where the notch starts: across is outward, up is the axis.
    let (s, k) = n.u[0].sin_cos();
    let normal = f.dir_to_world(v3([s, -k, 0.0]));
    let plane = SFrame::new(f.origin, normal, f.dir_to_world(v3([k, s, 0.0]))).map_err(err)?;
    let tool = sweep::revolve(&profile, &plane, f.origin, f.z, n.u[1] - n.u[0], "h").map_err(err)?;
    boolean::difference(&ring, &tool).map_err(err)
}

/// Seeded points of the part's own frame with their exact signed distance from its boundary.
fn points(n: &Notch, rng: &mut Rng) -> Vec<(P3, f64)> {
    let mut out = Vec::new();
    let floor = n.small * if n.top { n.v.sin() } else { n.v.cos() };
    // Azimuth from the middle of the notch, and how far a point is beyond the floor and within the sides.
    let half = 0.5 * (n.u[1] - n.u[0]);
    let place = |p: P3| {
        let d = p[1].atan2(p[0]) - 0.5 * (n.u[0] + n.u[1]);
        let within = half - (d - TAU * (d / TAU).round()).abs();
        let rho = p[0].hypot(p[1]);
        let beyond = if n.top { p[2] - floor } else { rho - n.big - floor };
        (beyond, if within.abs() < 0.25 * TAU { rho * within.sin() } else { rho * within.signum() })
    };
    while out.len() < 60 {
        let (u, v) = (rng.within(0.0, TAU), rng.within(0.0, TAU));
        let p = n.point(u, v);
        if n.depth([u, v]).abs() < 1e-3 {
            continue;
        }
        if n.depth([u, v]) > 0.0 {
            // A point of the torus that was cut away: straight to the floor, where the sides are farther.
            let (beyond, within) = place(p);
            if beyond < within {
                out.push((p, beyond));
            }
            continue;
        }
        let c = n.point(u, v + 0.5 * TAU);
        let step = [0.0, 3.0, -3.0][out.len() % 3];
        let q = [0, 1, 2].map(|k| p[k] + (p[k] - c[k]) / (2.0 * n.small) * step);
        // Outward the nearest point is `p`. Inward it is `p` too if the notch is farther away.
        let (beyond, within) = place(q);
        if step >= 0.0 || beyond < step || within < step {
            out.push((q, step));
        }
    }
    out
}

pub fn torus_with_a_cut_seam(r: &mut Report) -> Res<()> {
    let id = |s: &str| format!("3 torus with its seam cut: {s}");
    let mut rng = Rng::new("seam");
    for n in notches() {
        let which = match n.cuts() {
            [true, false] => "the seam u = 0 cut",
            [false, true] => "the seam v = 0 cut",
            _ => "both seams cut",
        };
        for at in [IDENTITY, SKEW] {
            let body = n.body(at, 0)?;
            let here = || format!("{which}, {n:?}, {at:?}");
            let torus = 4.0 * (0.5 * TAU).powi(2) * n.big * n.small;

            // The part itself: closed form, springrep's own, and ours as springrep reads it.
            let theirs = own(&n, at)?;
            let (area, volume) = measure::area_and_volume(&theirs);
            r.diff(&id("springrep's own area"), Who::Springrep, area / n.area() - 1.0, T_REL, "rel", here);
            r.diff(&id("springrep's own volume"), Who::Springrep, volume / n.volume() - 1.0, T_REL, "rel", here);
            let big = 0.1;
            let mut extents = vec![Some(Span::Rect(-big, big, -big, big)); FACES];
            extents[0] = None;
            if !n.top {
                extents[1] = Some(Span::Axial(-big, big));
            }
            let ours = Ours { body, extents };
            let c = compose(&ours, Unit::Mm, Refer::Basis)?;
            let read = step::read(&c.bytes, "x").map_err(|e| format!("{}: {e}", here()))?;
            let (area, volume) = measure::area_and_volume(&read.brep);
            r.diff(&id("our body's area, by springrep"), Who::Ours, area / n.area() - 1.0, T_REL, "rel", here);
            r.diff(&id("our body's volume, by springrep"), Who::Ours, volume / n.volume() - 1.0, T_REL, "rel", here);
            let want = [ours.body.faces().len(), ours.body.edges().len(), ours.body.vertices().len()];
            r.yes(&id("counts as read"), Who::Ours, counts(&read.brep) == want, here);

            // The area that our trimming leaves of the torus face, against springrep's.
            let k = c.faces.iter().position(|&f| read.face_sources.first() == Some(&f));
            let torus_face = torus_of(&ours.body)?;
            if k != Some(torus_face.index()) {
                return Err("the torus is not the first face read".into());
            }
            let first = read.brep.face_ids().next().ok_or("no face")?;
            let by_springrep = measure::face_area(&read.brep, first);
            let d = by_springrep / n.torus_area() - 1.0;
            r.diff(&id("springrep's area of the torus face"), Who::Springrep, d, T_REL, "rel", here);
            let pc = derive_pcurves(&ours.body, DEFAULT_TOL_M).map_err(err)?;
            let ix = TrimIndex::build(&ours.body, &pc, torus_face).map_err(err)?;
            let mut left = 0.0;
            let cell = TAU / f64::from(GRID);
            for j in 0..GRID {
                let v = (f64::from(j) + 0.5) * cell;
                let mut inside = 0u32;
                for i in 0..GRID {
                    let class = classify_uv(&ix, (f64::from(i) + 0.5) * cell, v, 1e-8).map_err(err)?;
                    inside += u32::from(class != TrimClass::Outside);
                }
                left += f64::from(inside) * cell * cell * n.small * (n.big + n.small * v.cos());
            }
            r.diff(&id("area our trimming leaves"), Who::Ours, (left - by_springrep) / torus, T_SHARE, "share", || {
                format!(
                    "{left:.0} mm2 instead of {by_springrep:.0} (springrep) and {:.0} (exact): {}",
                    n.torus_area(),
                    here()
                )
            });

            // Distances and sides.
            let t = target(&ours.body)?;
            let (near, rays) = (Nearest::boundary(&theirs).map_err(err)?, Rays::new(&theirs).map_err(err)?);
            let (dist_id, side_id) = (id("distance"), id("inside or outside, where stated"));
            for (l, x) in points(&n, &mut rng) {
                let p = at.point(l);
                let nearest = near.to(v3(p)).map_err(err)?.distance;
                let here = || format!("query local {l:?}, exact {x}, springrep {nearest}: {}", here());
                r.diff(&dist_id, Who::Springrep, nearest - x.abs(), T_FACE, "mm", here);
                let sign = match project(&t, p, None) {
                    Ok(Some(h)) => {
                        r.diff(&dist_id, Who::Ours, h.distance * 1e3 - x.abs(), T_FACE, "mm", here);
                        h.sign
                    }
                    e => {
                        r.refused(&dist_id, Who::Ours, T_FACE, "mm", || format!("{} {:?}", here(), e.as_ref().err()));
                        continue;
                    }
                };
                if x.abs() > T_FACE {
                    let want = if x < 0.0 { Side::Inside } else { Side::Outside };
                    r.yes(&side_id, Who::Springrep, rays.side(v3(p)) == want, here);
                    if let HitSign::Cad(s @ (SignStatus::Outside | SignStatus::Inside)) = sign {
                        r.yes(&side_id, Who::Ours, (s == SignStatus::Inside) == (x < 0.0), here);
                    }
                }
            }
        }
    }
    Ok(())
}
