//! A torus with a notch, as a solid whose torus face keeps what the notch leaves of its two seams. All edges
//! are arcs and lines, so the volume, the areas and the side of every point have a closed form. Millimetres.
//! The includer has a `mod solids`.

#![allow(dead_code)]

use std::f64::consts::{PI, TAU};

use fid_geo_cad::{Body, BodyBuilder, CurveDef, CurveParams, FaceIx, Frame, Sense, SurfaceDef, SurfaceParams};
use fid_geo_nurbs::AnalyticSurface;

use super::solids::{err, metres, Place, Res, P3};

/// What is cut away of the torus of radii `big`, `small` about z between the azimuths `u`: what is
/// higher than the tube's angle `v` reaches (`top`), or farther out.
#[derive(Debug, Clone, Copy)]
pub struct Notch {
    pub big: f64,
    pub small: f64,
    pub u: [f64; 2],
    pub v: f64,
    pub top: bool,
}

/// The face of the torus and those of the notch, in this order: floor, side at `u[1]`, side at `u[0]`.
pub const FACES: usize = 4;

impl Notch {
    /// The tube angles between which the torus is cut.
    pub fn range(&self) -> [f64; 2] {
        if self.top {
            [self.v, PI - self.v]
        } else {
            [-self.v, self.v]
        }
    }

    /// Whether the notch cuts the circle `u = 0`, and the circle `v = 0`.
    pub fn cuts(&self) -> [bool; 2] {
        [self.u[0] < 0.0, !self.top]
    }

    /// How far a point of the parameter plane lies inside the window that the notch leaves in the torus (negative
    /// outside), radians.
    pub fn depth(&self, uv: [f64; 2]) -> f64 {
        super::torus::Rect::new(self.u, self.range(), true).depth(uv)
    }

    fn rho(&self, v: f64) -> f64 {
        self.big + self.small * v.cos()
    }

    /// A point of the torus.
    pub fn point(&self, u: f64, v: f64) -> P3 {
        let rho = self.rho(v);
        [rho * u.cos(), rho * u.sin(), self.small * v.sin()]
    }

    /// How far the plane or cylinder of the floor is from the middle of the tube.
    fn off(&self) -> f64 {
        self.small * if self.top { self.v.sin() } else { self.v.cos() }
    }

    /// The part of the disc of the tube that is cut away.
    fn segment(&self) -> f64 {
        let (r, h) = (self.small, self.off());
        r * r * (h / r).acos() - h * (r * r - h * h).sqrt()
    }

    pub fn volume(&self) -> f64 {
        let (r, h) = (self.small, self.off());
        let moment = if self.top { 0.0 } else { 2.0 / 3.0 * (r * r - h * h).powf(1.5) };
        TAU * PI * self.big * r * r - (self.u[1] - self.u[0]) * (self.big * self.segment() + moment)
    }

    /// What is left of the torus.
    pub fn torus_area(&self) -> f64 {
        let [lo, hi] = self.range();
        let ring = self.big * (hi - lo) + self.small * (hi.sin() - lo.sin());
        TAU * TAU * self.big * self.small - (self.u[1] - self.u[0]) * self.small * ring
    }

    pub fn area(&self) -> f64 {
        let chord = 2.0 * (self.small * self.small - self.off() * self.off()).sqrt();
        let along = if self.top { self.big } else { self.big + self.off() };
        self.torus_area() + (self.u[1] - self.u[0]) * along * chord + 2.0 * self.segment()
    }

    /// The solid. The loop of its torus face starts `from` coedges later than at the crossing of the seams.
    pub fn body(&self, at: Place, from: usize) -> Res<Body> {
        let mut b = BodyBuilder::new(*b"torus-notch-0000");
        let frame = |o: P3, z: P3, x: P3| Frame { origin: metres(at.point(o)), axis: at.dir(z), ref_dir: at.dir(x) };
        let (up, x) = ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let arc = |frame: Frame, radius: f64| {
            CurveDef::analytic(CurveParams::Circle { frame, radius: radius / 1000.0 }).map_err(err)
        };
        let out = |u: f64| [u.cos(), u.sin(), 0.0];
        // Along u at a constant v, and along v at a constant u.
        let round = |v: f64| arc(frame([0.0, 0.0, self.small * v.sin()], up, x), self.rho(v));
        let tube = |u: f64| {
            let e = out(u);
            arc(frame([self.big * e[0], self.big * e[1], 0.0], [e[1], -e[0], 0.0], e), self.small)
        };
        let ([u0, u1], [v0, v1], [cut_u, cut_v]) = (self.u, self.range(), self.cuts());

        let vertex = |b: &mut BodyBuilder, u: f64, v: f64| b.add_vertex(metres(at.point(self.point(u, v))), None);
        let corner = [(u0, v0), (u1, v0), (u1, v1), (u0, v1)].map(|(u, v)| vertex(&mut b, u, v));
        // Where the seams meet, and where they end at the notch.
        let cross = (!(cut_u && cut_v)).then(|| vertex(&mut b, 0.0, 0.0));
        let ends_u = cut_u.then(|| [vertex(&mut b, 0.0, v0), vertex(&mut b, 0.0, v1)]);
        let ends_v = cut_v.then(|| [vertex(&mut b, u0, 0.0), vertex(&mut b, u1, 0.0)]);

        // The four sides of the window, in one or two pieces.
        let side = |b: &mut BodyBuilder, c: CurveDef, a: usize, z: usize, range: [f64; 2], mid: Option<usize>| match mid
        {
            None => vec![b.add_edge(Some(c), a, z, range, None)],
            Some(m) => vec![
                b.add_edge(Some(c.clone()), a, m, [range[0], 0.0], None),
                b.add_edge(Some(c), m, z, [0.0, range[1]], None),
            ],
        };
        let low = side(&mut b, round(v0)?, corner[0], corner[1], self.u, ends_u.map(|e| e[0]));
        let high = side(&mut b, round(v1)?, corner[3], corner[2], self.u, ends_u.map(|e| e[1]));
        let left = side(&mut b, tube(u0)?, corner[0], corner[3], [v0, v1], ends_v.map(|e| e[0]));
        let right = side(&mut b, tube(u1)?, corner[1], corner[2], [v0, v1], ends_v.map(|e| e[1]));

        // What is left of the seams, from the crossing on.
        let (at_u, at_v) = (tube(0.0)?, round(0.0)?);
        let seam = |b: &mut BodyBuilder, c: &CurveDef, ends: Option<[usize; 2]>, [lo, hi]: [f64; 2]| match (ends, cross)
        {
            (None, Some(o)) => vec![b.add_edge(Some(c.clone()), o, o, [0.0, TAU], None)],
            (Some([e0, e1]), Some(o)) => vec![
                b.add_edge(Some(c.clone()), o, e0, [0.0, lo], None),
                b.add_edge(Some(c.clone()), e1, o, [hi, TAU], None),
            ],
            (Some([e0, e1]), None) => vec![b.add_edge(Some(c.clone()), e1, e0, [hi, TAU + lo], None)],
            (None, None) => unreachable!("only a cut seam has no crossing"),
        };
        // `u = 0` runs along v, and is cut at the ends of the window in v.
        let seam_u = seam(&mut b, &at_u, ends_u, [v0, v1]);
        let seam_v = seam(&mut b, &at_v, ends_v, [u0, u1]);

        let same = |e: usize| (e, Sense::Same);
        let back = |e: usize| (e, Sense::Reversed);
        let rev = |es: &[usize]| es.iter().rev().map(|&e| back(e)).collect::<Vec<_>>();
        // Counter-clockwise round the square of the chart, where the window takes away a bite of its sides.
        let mut walk = Vec::new();
        match (cut_u, cut_v) {
            (true, false) => {
                walk.push(same(seam_v[0]));
                walk.extend([same(seam_u[0]), back(low[0]), same(left[0]), same(high[0]), same(seam_u[1])]);
                walk.push(back(seam_v[0]));
                walk.extend([back(seam_u[1]), same(high[1]), back(right[0]), back(low[1]), back(seam_u[0])]);
            }
            (false, true) => {
                walk.extend([same(seam_v[0]), same(left[1]), same(high[0]), back(right[1]), same(seam_v[1])]);
                walk.push(same(seam_u[0]));
                walk.extend([back(seam_v[1]), back(right[0]), back(low[0]), same(left[0]), back(seam_v[0])]);
                walk.push(back(seam_u[0]));
            }
            (true, true) => {
                walk.extend([same(seam_v[0]), same(left[1]), same(high[0]), same(seam_u[0]), back(low[0])]);
                walk.extend([same(left[0]), back(seam_v[0]), back(right[0]), back(low[1]), back(seam_u[0])]);
                walk.extend([same(high[1]), back(right[1])]);
            }
            (false, false) => return Err("the notch cuts no seam".into()),
        }
        let n = walk.len();
        walk.rotate_left(from % n);

        // The lines of the floor, from the low side of the window to the high one.
        let line = |b: &mut BodyBuilder, u: f64, from: usize, to: usize| -> Res<usize> {
            let (p, q) = (self.point(u, v0), self.point(u, v1));
            let d = [0, 1, 2].map(|k| q[k] - p[k]);
            let long = d.iter().map(|x| x * x).sum::<f64>().sqrt();
            let f = frame(p, [-u.sin(), u.cos(), 0.0], d.map(|x| x / long));
            let c = CurveDef::analytic(CurveParams::Line { frame: f }).map_err(err)?;
            Ok(b.add_edge(Some(c), from, to, [0.0, long / 1000.0], None))
        };
        let line0 = line(&mut b, u0, corner[0], corner[3])?;
        let line1 = line(&mut b, u1, corner[1], corner[2])?;
        let fwd = |es: &[usize]| es.iter().map(|&e| same(e)).collect::<Vec<_>>();
        let floor = [fwd(&low), vec![same(line1)], rev(&high), vec![back(line0)]].concat();
        let side1 = [fwd(&right), vec![back(line1)]].concat();
        let side0 = [vec![same(line0)], rev(&left)].concat();

        let plane = |f: Frame| SurfaceParams::Plane { frame: f };
        let on = |u: f64| {
            let e = out(u);
            [self.big * e[0], self.big * e[1], 0.0]
        };
        let base = if self.top {
            plane(frame([0.0, 0.0, self.off()], up, x))
        } else {
            SurfaceParams::Cylinder { frame: frame([0.0; 3], up, x), radius: (self.big + self.off()) / 1000.0 }
        };
        let torus = SurfaceParams::Torus {
            frame: frame([0.0; 3], up, x),
            major_radius: self.big / 1000.0,
            minor_radius: self.small / 1000.0,
        };
        let faces = [
            (torus, walk),
            (base, floor),
            (plane(frame(on(u1), [u1.sin(), -u1.cos(), 0.0], out(u1))), side1),
            (plane(frame(on(u0), [-u0.sin(), u0.cos(), 0.0], out(u0))), side0),
        ];
        let mut all = Vec::new();
        for (i, (surface, walk)) in faces.into_iter().enumerate() {
            let cs = walk.into_iter().map(|(e, s)| b.add_coedge(e, s, None, None)).collect();
            let l = b.add_loop(cs, true, None);
            all.push(b.add_face(
                SurfaceDef::analytic(surface).map_err(err)?,
                Sense::Same,
                vec![l],
                Some(&format!("f{i:03}")),
            ));
        }
        b.add_shell(all, true);
        b.build().map_err(err)
    }
}

/// The face on the torus.
pub fn torus_of(body: &Body) -> Res<FaceIx> {
    let f = body.faces().iter().position(|f| matches!(f.surface().as_analytic(), Some(AnalyticSurface::Torus(_))));
    let f = &body.faces()[f.ok_or("no torus")?];
    let l = f.loops().first().and_then(|&l| body.r#loop(l)).ok_or("no loop")?;
    Ok(l.face())
}

/// Notches that cut the one seam, the other, or both, from narrow to most of the way round.
pub fn notches() -> Vec<Notch> {
    let mut out = Vec::new();
    for half in [0.2, 0.9, 1.7, 2.8] {
        for v in [0.3, 0.8, 1.3] {
            for (u, top) in [([-half, half], true), ([3.0 - half, 3.0 + half], false), ([-half, half], false)] {
                out.push(Notch { big: 30.0, small: 10.0, u, v, top });
            }
        }
    }
    out
}
