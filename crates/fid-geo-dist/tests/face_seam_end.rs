//! GEO.DIST.FACE.ONE: a face that is closed around a seam and open at both ends, of every kind of surface, and the
//! same shapes as splines. The seam ends where the face does; its line or circle goes on.
//!
//! Every face is a line or an arc of a half plane turned about z, so the distance is that of the half plane.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../../fid-geo-cad/tests/common/mod.rs"]
mod common;

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use fid_geo_cad::{
    derive_pcurves, Body, BodyBuilder, CurveDef, CurveParams, FaceIx, Frame, Sense, SurfaceDef, SurfaceParams,
    DEFAULT_TOL_M,
};
use fid_geo_dist::{FaceProjection, FaceProjector, FaceQueryOptions, FaceSetTarget, ProjectionOptions, SignStatus};
use fid_geo_nurbs::{NurbsCurve, NurbsCurveParts, NurbsSurface, NurbsSurfaceParts};
use fid_geo_types::FrameRef;

type V2 = [f64; 2];
type V3 = [f64; 3];

/// A whole circle as one rational piece of degree 5, points and weights.
const TURN: [(V2, f64); 6] = [
    ([1.0, 0.0], 5.0),
    ([1.0, 4.0], 1.0),
    ([-3.0, 2.0], 1.0),
    ([-3.0, -2.0], 1.0),
    ([1.0, -4.0], 1.0),
    ([1.0, 0.0], 5.0),
];

/// What is turned, in (distance from the axis, height).
#[derive(Clone, Copy, Debug)]
enum Profile {
    Line(V2, V2),
    /// Centre, radius, and the angles of both ends, less than half a turn apart.
    Arc(V2, f64, V2),
}

impl Profile {
    fn ends(self) -> [V2; 2] {
        match self {
            Profile::Line(a, b) => [a, b],
            Profile::Arc(c, r, a) => a.map(|a| [c[0] + r * a.cos(), c[1] + r * a.sin()]),
        }
    }

    fn distance(self, p: V2) -> f64 {
        let to = |q: V2| (p[0] - q[0]).hypot(p[1] - q[1]);
        let [a, b] = self.ends();
        let along = match self {
            Profile::Line(..) => {
                let d = [b[0] - a[0], b[1] - a[1]];
                let t = ((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / (d[0] * d[0] + d[1] * d[1]);
                (0.0..=1.0).contains(&t).then(|| to([a[0] + t * d[0], a[1] + t * d[1]]))
            }
            Profile::Arc(c, r, [from, until]) => {
                let t = (p[1] - c[1]).atan2(p[0] - c[0]);
                let t = from + (t - from).rem_euclid(TAU);
                (t <= until).then(|| (to(c) - r).abs())
            }
        };
        along.unwrap_or(f64::INFINITY).min(to(a)).min(to(b))
    }

    fn surface(self) -> SurfaceParams {
        let frame = |o: f64| Frame { origin: [0.0, 0.0, o], axis: [0.0, 0.0, 1.0], ref_dir: [1.0, 0.0, 0.0] };
        match self {
            Profile::Line(a, b) if a[1] == b[1] => SurfaceParams::Plane { frame: frame(a[1]) },
            Profile::Line(a, b) if a[0] == b[0] => SurfaceParams::Cylinder { frame: frame(a[1]), radius: a[0] },
            Profile::Line(a, b) => {
                let half_angle = ((b[0] - a[0]) / (b[1] - a[1])).atan();
                SurfaceParams::Cone { frame: frame(a[1]), radius: a[0], half_angle }
            }
            Profile::Arc([0.0, z], radius, _) => SurfaceParams::Sphere { frame: frame(z), radius },
            Profile::Arc([major, z], minor, _) => {
                SurfaceParams::Torus { frame: frame(z), major_radius: major, minor_radius: minor }
            }
        }
    }

    /// The surface as a rational spline without a crease, closed as the importer marks it.
    fn spline(self, at: Place) -> NurbsSurface {
        let [a, b] = self.ends();
        let rows: Vec<(V2, f64)> = match self {
            Profile::Line(..) => vec![(a, 1.0), (b, 1.0)],
            Profile::Arc(c, r, [from, until]) => {
                let (mid, half) = (f64::midpoint(from, until), (until - from) / 2.0);
                let far = r / half.cos();
                vec![(a, 1.0), ([c[0] + far * mid.cos(), c[1] + far * mid.sin()], half.cos()), (b, 1.0)]
            }
        };
        let (mut ctrl, mut weights) = (Vec::new(), Vec::new());
        for (t, w) in TURN {
            for (q, wq) in &rows {
                ctrl.push(at.point([q[0] * t[0], q[0] * t[1], q[1]]));
                weights.push(w * wq);
            }
        }
        let n = rows.len();
        NurbsSurface::new(NurbsSurfaceParts {
            degree_u: 5,
            degree_v: n - 1,
            knots_u: [[0.0; 6], [1.0; 6]].concat(),
            knots_v: (0..2 * n).map(|k| if k < n { 0.0 } else { 1.0 }).collect(),
            n_u: 6,
            n_v: n,
            ctrl,
            weights: Some(weights),
            periodic_u: true,
            periodic_v: false,
        })
        .unwrap()
    }

    /// Whether the surface's own normal is to the left of the way from the first end to the last.
    fn reversed(self) -> bool {
        matches!(self, Profile::Line(a, b) if if a[1] == b[1] { b[0] > a[0] } else { b[1] < a[1] })
    }
}

/// A turn about an axis through the origin, then a shift.
#[derive(Clone, Copy, Debug)]
struct Place {
    rows: [V3; 3],
    by: V3,
}

impl Place {
    fn new(axis: V3, angle: f64, by: V3) -> Place {
        let len = axis.iter().map(|a| a * a).sum::<f64>().sqrt();
        let [x, y, z] = axis.map(|a| a / len);
        let (s, c) = angle.sin_cos();
        let d = 1.0 - c;
        let rows = [
            [c + x * x * d, x * y * d - z * s, x * z * d + y * s],
            [y * x * d + z * s, c + y * y * d, y * z * d - x * s],
            [z * x * d - y * s, z * y * d + x * s, c + z * z * d],
        ];
        Place { rows, by }
    }

    fn dir(self, v: V3) -> V3 {
        self.rows.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2])
    }

    fn point(self, p: V3) -> V3 {
        let d = self.dir(p);
        [0, 1, 2].map(|i| d[i] + self.by[i])
    }

    fn frame(self, f: Frame) -> Frame {
        Frame { origin: self.point(f.origin), axis: self.dir(f.axis), ref_dir: self.dir(f.ref_dir) }
    }

    fn surface(self, s: SurfaceParams) -> SurfaceParams {
        match s {
            SurfaceParams::Plane { frame } => SurfaceParams::Plane { frame: self.frame(frame) },
            SurfaceParams::Cylinder { frame, radius } => SurfaceParams::Cylinder { frame: self.frame(frame), radius },
            SurfaceParams::Cone { frame, radius, half_angle } => {
                SurfaceParams::Cone { frame: self.frame(frame), radius, half_angle }
            }
            SurfaceParams::Sphere { frame, radius } => SurfaceParams::Sphere { frame: self.frame(frame), radius },
            SurfaceParams::Torus { frame, major_radius, minor_radius } => {
                SurfaceParams::Torus { frame: self.frame(frame), major_radius, minor_radius }
            }
        }
    }
}

/// What the walls are made of.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Walls {
    Analytic,
    /// Splines, planes included.
    Spline,
    /// Splines between planes, as an extruded profile comes from a CAD system.
    Extruded,
    /// The same with the seam as a spline.
    Lofted,
}

impl Walls {
    fn between_planes(self) -> bool {
        matches!(self, Walls::Extruded | Walls::Lofted)
    }
}

/// The profiles one after the other, each a face with a seam at angle 0; the last one ends where the first begins
/// when there is more than one.
fn turned(profiles: &[Profile], walls: Walls, at: Place) -> Body {
    let mut b = BodyBuilder::new([4; 16]);
    let mut corners: Vec<V2> = profiles.iter().map(|p| p.ends()[0]).collect();
    if profiles.len() == 1 {
        corners.push(profiles[0].ends()[1]);
    }
    let x = [1.0, 0.0, 0.0];
    let rims: Vec<_> = corners
        .iter()
        .map(|c| {
            let v = b.add_vertex(at.point([c[0], 0.0, c[1]]), None);
            let frame = at.frame(Frame { origin: [0.0, 0.0, c[1]], axis: [0.0, 0.0, 1.0], ref_dir: x });
            let circle = CurveDef::analytic(CurveParams::Circle { frame, radius: c[0] }).unwrap();
            (v, b.add_edge(Some(circle), v, v, [0.0, TAU], None))
        })
        .collect();
    let mut faces = Vec::new();
    for (k, &shape) in profiles.iter().enumerate() {
        let (from, to) = (rims[k], rims[(k + 1) % rims.len()]);
        let flat = matches!(shape, Profile::Line(p, q) if p[1] == q[1]);
        let spline = walls == Walls::Spline || (walls.between_planes() && !flat);
        let sense = if spline || !shape.reversed() { Sense::Same } else { Sense::Reversed };
        let ring = [(from.1, Sense::Same), (to.1, Sense::Reversed)];
        let loops = if flat && walls.between_planes() {
            let outer = usize::from(to_the_right(shape));
            [0, 1].map(|i| (vec![ring[i]], i == outer)).to_vec()
        } else {
            let (curve, range) = match shape {
                Profile::Line(p, q) => {
                    let d = [q[0] - p[0], q[1] - p[1]];
                    let len = d[0].hypot(d[1]);
                    let ref_dir = [d[0] / len, 0.0, d[1] / len];
                    let frame = Frame { origin: [p[0], 0.0, p[1]], axis: [0.0, 1.0, 0.0], ref_dir };
                    (CurveParams::Line { frame: at.frame(frame) }, [0.0, len])
                }
                Profile::Arc(c, radius, angles) => {
                    let frame = Frame { origin: [c[0], 0.0, c[1]], axis: [0.0, -1.0, 0.0], ref_dir: x };
                    (CurveParams::Circle { frame: at.frame(frame), radius }, angles)
                }
            };
            let (curve, range) = if walls == Walls::Lofted {
                let ctrl = shape.ends().map(|e| at.point([e[0], 0.0, e[1]])).to_vec();
                let knots = vec![0.0, 0.0, 1.0, 1.0];
                let parts = NurbsCurveParts { degree: 1, knots, ctrl, weights: None, periodic: false };
                (CurveDef::nurbs(NurbsCurve::new(parts).unwrap()), [0.0, 1.0])
            } else {
                (CurveDef::analytic(curve), range)
            };
            let seam = b.add_edge(Some(curve.unwrap()), from.0, to.0, range, None);
            vec![(vec![ring[0], (seam, Sense::Same), ring[1], (seam, Sense::Reversed)], true)]
        };
        let loops = loops
            .into_iter()
            .map(|(l, outer)| {
                let cs = l.into_iter().map(|(e, s)| b.add_coedge(e, s, None, None)).collect();
                b.add_loop(cs, outer, None)
            })
            .collect();
        let surface = if spline {
            SurfaceDef::nurbs(shape.spline(at))
        } else {
            SurfaceDef::analytic(at.surface(shape.surface()))
        };
        faces.push(b.add_face(surface.unwrap(), sense, loops, None));
    }
    b.add_shell(faces, profiles.len() > 1);
    b.build().unwrap()
}

/// Whether the profile runs away from the axis.
fn to_the_right(p: Profile) -> bool {
    let [a, b] = p.ends();
    b[0] > a[0]
}

#[test]
fn a_seam_ends_with_its_face() {
    let shapes = [
        Profile::Line([0.02, 0.0], [0.01, 0.0]),
        Profile::Line([0.02, 0.0], [0.02, 0.03]),
        Profile::Line([0.01, 0.0], [0.03, 0.03]),
        Profile::Arc([0.0, 0.0], 0.03, [-0.5, 0.9]),
        Profile::Arc([0.05, 0.0], 0.01, [-1.0, 1.2]),
        Profile::Arc([0.05, 0.0], 0.01, [PI - 1.0, PI + 0.6]),
    ];
    let mut wrong = Vec::new();
    for shape in shapes {
        for walls in [Walls::Analytic, Walls::Spline] {
            let body = turned(&[shape], walls, Place::new([0.0, 0.0, 1.0], 0.0, [0.0; 3]));
            let f: FaceIx = body.shells()[0].faces()[0];
            let face = FaceProjector::new(&body, &derive_pcurves(&body, DEFAULT_TOL_M).unwrap(), f).unwrap();
            for k in 0..120u32 {
                let part = |m: u32| f64::from(k.wrapping_mul(m) % 1009) / 1009.0;
                // Around both ends of the seam: in its plane, beside it, and some all around.
                let end = shape.ends()[k as usize % 2];
                let q = [end[0] + 0.01 * (2.0 * part(101) - 1.0), end[1] + 0.01 * (2.0 * part(487) - 1.0)];
                let angle = match k % 3 {
                    0 => 0.0,
                    1 => 0.2 * (part(17) - 0.5),
                    _ => TAU * part(17),
                };
                let (rho, want) = (q[0].abs(), shape.distance([q[0].abs(), q[1]]));
                let p = [rho * angle.cos(), rho * angle.sin(), q[1]];
                let hit = match face.project(p, FaceQueryOptions::default()).unwrap() {
                    FaceProjection::Hit(h) => h,
                    other => panic!("{other:?}"),
                };
                if (hit.distance - want).abs() > 1e-10 {
                    wrong.push(format!("{shape:?} {walls:?} {p:?}: {want} {hit:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// A hollow profile, extruded or tapered, as splines between two planes: points around it and in its hole, near and far.
#[test]
fn an_extruded_ring_ends_at_its_caps() {
    let places = [
        Place::new([0.0, 0.0, 1.0], 0.0, [0.0; 3]),
        Place::new([1.0, 0.0, 0.0], FRAC_PI_2, [0.1, -0.2, 0.3]),
        Place::new([1.0, 2.0, -3.0], 1.234, [-0.4, 0.5, 0.05]),
    ];
    // Corners in the order that has the material to the left.
    let rings: [[V2; 4]; 2] = [
        [[0.01, 0.0], [0.02, 0.0], [0.02, 0.03], [0.01, 0.03]],
        [[0.014, 0.0], [0.02, 0.0], [0.012, 0.03], [0.006, 0.03]],
    ];
    let mut wrong = Vec::new();
    for ring in rings {
        let sides = [0, 1, 2, 3].map(|k| Profile::Line(ring[k], ring[(k + 1) % 4]));
        for (at, walls) in places.into_iter().flat_map(|at| [(at, Walls::Extruded), (at, Walls::Lofted)]) {
            let body = turned(&sides, walls, at);
            let faces = body.shells()[0].faces().to_vec();
            let target = FaceSetTarget::new(&body, FrameRef::from_bytes([1; 16]), &faces).unwrap();
            for k in 0..108u32 {
                let part = |m: u32| 2.0 * f64::from(k.wrapping_mul(m) % 1009) / 1009.0 - 1.0;
                let reach = [0.003, 0.01, 0.05][k as usize % 3];
                let end = ring[k as usize % 4];
                let (r, z) = (end[0] + reach * part(101), end[1] + reach * part(487));
                let angle = [0.0, 0.1 * part(17), PI * part(17)][k as usize / 3 % 3];
                let q = [r.abs(), z];
                let want = sides.iter().map(|s| s.distance(q)).fold(f64::INFINITY, f64::min);
                // Left of every side: in the material.
                let within = sides.iter().all(|s| {
                    let [a, b] = s.ends();
                    (b[0] - a[0]) * (q[1] - a[1]) > (b[1] - a[1]) * (q[0] - a[0])
                });
                let p = at.point([q[0] * angle.cos(), q[0] * angle.sin(), z]);
                let (_, hit) = target.closest(p, &ProjectionOptions::default()).unwrap().unwrap();
                let side = target.incidence().signed(p, &hit).map(|s| s.status);
                let right = if within { SignStatus::Inside } else { SignStatus::Outside };
                if (hit.distance - want).abs() > 1e-10 || (want > 1e-7 && side != Ok(right)) {
                    wrong.push(format!("{walls:?} {ring:?} {at:?} {p:?}: {want} {right:?} {hit:?} {side:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// An elbow whose section is an oval of splines, and whose seam is an arc: made and measured by an independent
/// program (`fixtures/geo/dist/face/elbow`).
#[test]
fn an_elbow_with_an_arc_for_a_seam() {
    let dir = "../../dist/face/elbow";
    let body = common::builder(&common::load(&format!("{dir}/elbow.json"))).build().unwrap();
    let all: Vec<FaceIx> = body.shells().iter().flat_map(|s| s.faces().to_vec()).collect();
    let t = FaceSetTarget::new(&body, FrameRef::from_bytes([7; 16]), &all).unwrap();
    let points = std::fs::read_to_string(format!("{}{dir}/points.txt", common::DIR)).unwrap();
    let mut bad = Vec::new();
    for line in points.lines() {
        let n: Vec<f64> = line.split(' ').map(|x| x.parse().unwrap()).collect();
        let p = [n[0] / 1e3, n[1] / 1e3, n[2] / 1e3];
        let (_, hit) = t.closest(p, &ProjectionOptions::default()).unwrap().unwrap();
        let side = t.incidence().signed(p, &hit).unwrap().status;
        let expected = if n[4] == 1.0 { SignStatus::Outside } else { SignStatus::Inside };
        // Nanometres from the surface the side is that of the rounding of the program's figures.
        if (hit.distance * 1e3 - n[3]).abs() > 1e-6 || (n[3] > 1e-5 && side != expected) {
            bad.push(format!("{line}: {} {side:?} {:?}", hit.distance * 1e3, hit.feature));
        }
    }
    assert!(points.lines().count() == 900 && bad.is_empty(), "{}: {:#?}", bad.len(), bad.first());
}
