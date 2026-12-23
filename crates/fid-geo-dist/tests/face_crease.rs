//! GEO.DIST.FACE.ONE and INCID: spline walls that are only continuous along some knot lines. They can be smooth
//! there, like the arcs of a circle, or bend. What counts is the surface on both sides, not the knots.
//!
//! The expected distances are in closed form: every wall is a polygon that is extruded, or turned about the z axis.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_geo_cad::{Body, BodyBuilder, Curve2, CurveDef, FaceIx, Frame, Sense, SurfaceDef, SurfaceParams};
use fid_geo_dist::{FaceFeature, FaceHit, FaceSetTarget, Incid, ProjectionOptions, SignStatus};
use fid_geo_nurbs::{NurbsCurve, NurbsCurveParts, NurbsSurface, NurbsSurfaceParts, Surface};
use fid_geo_types::FrameRef;
use std::f64::consts::{FRAC_1_SQRT_2, PI, TAU};

type V2 = [f64; 2];
type V3 = [f64; 3];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// A direction of a spline: its degree and knots. Every knot inside has the multiplicity of the degree.
#[derive(Clone)]
struct Way {
    degree: usize,
    knots: Vec<f64>,
}

impl Way {
    fn new(degree: usize, parts: usize) -> Way {
        let mut knots = vec![0.0];
        (0..=parts).for_each(|k| knots.extend(vec![k as f64; degree]));
        knots.push(parts as f64);
        Way { degree, knots }
    }

    fn count(&self) -> usize {
        self.knots.len() - self.degree - 1
    }

    fn end(&self) -> f64 {
        self.knots[self.knots.len() - 1]
    }
}

/// A corner chain as a spline of this degree: control points on its sides.
fn chain(corners: &[V2], degree: usize) -> Vec<V2> {
    let mut out = vec![corners[0]];
    for w in corners.windows(2) {
        for k in 1..=degree {
            let t = k as f64 / degree as f64;
            out.push(if k == degree { w[1] } else { [0, 1].map(|i| w[0][i] + t * (w[1][i] - w[0][i])) });
        }
    }
    out
}

/// A closed wall between two planes: control points along the section, then up.
struct Wall {
    around: Way,
    up: Way,
    ctrl: Vec<V3>,
    /// Of the section.
    weights: Vec<f64>,
}

impl Wall {
    fn curve(&self, way: &Way, ctrl: Vec<V3>, weights: Option<Vec<f64>>) -> CurveDef {
        let parts = NurbsCurveParts { degree: way.degree, knots: way.knots.clone(), ctrl, weights, periodic: false };
        CurveDef::nurbs(NurbsCurve::new(parts).unwrap()).unwrap()
    }

    fn surface(&self) -> NurbsSurface {
        let n_v = self.up.count();
        NurbsSurface::new(NurbsSurfaceParts {
            degree_u: self.around.degree,
            degree_v: self.up.degree,
            knots_u: self.around.knots.clone(),
            knots_v: self.up.knots.clone(),
            n_u: self.around.count(),
            n_v,
            ctrl: self.ctrl.clone(),
            weights: Some(self.weights.iter().flat_map(|&w| vec![w; n_v]).collect()),
            periodic_u: false,
            periodic_v: false,
        })
        .unwrap()
    }

    /// The wall and its two caps.
    fn body(&self) -> Body {
        let (n, m) = (self.around.count(), self.up.count());
        let (u, v) = (self.around.end(), self.up.end());
        let row = |j: usize| (0..n).map(|i| self.ctrl[i * m + j]).collect::<Vec<_>>();
        let mut b = BodyBuilder::new([6; 16]);
        b.add_vertex(self.ctrl[0], None);
        b.add_vertex(self.ctrl[m - 1], None);
        let seam = b.add_edge(Some(self.curve(&self.up, self.ctrl[..m].to_vec(), None)), 0, 1, [0.0, v], None);
        let rims = [(0, 0), (m - 1, 1)].map(|(j, at)| {
            let c = self.curve(&self.around, row(j), Some(self.weights.clone()));
            b.add_edge(Some(c), at, at, [0.0, u], None)
        });
        let line = |at: V2, d: V2| Some(Curve2::line(at, d).unwrap());
        let uses = [
            (rims[0], Sense::Same, line([0.0, 0.0], [1.0, 0.0])),
            (seam, Sense::Same, line([u, 0.0], [0.0, 1.0])),
            (rims[1], Sense::Reversed, line([0.0, v], [1.0, 0.0])),
            (seam, Sense::Reversed, line([0.0, 0.0], [0.0, 1.0])),
        ];
        let uses = uses.map(|(e, s, pc)| b.add_coedge(e, s, pc, None)).to_vec();
        let lp = b.add_loop(uses, true, None);
        let mut faces = vec![b.add_face(SurfaceDef::nurbs(self.surface()).unwrap(), Sense::Same, vec![lp], None)];
        for (rim, j, z, sense) in [(rims[0], 0, -1.0, Sense::Reversed), (rims[1], m - 1, 1.0, Sense::Same)] {
            let c = b.add_coedge(rim, sense, None, None);
            let lp = b.add_loop(vec![c], true, None);
            let frame = Frame { origin: [0.0, 0.0, self.ctrl[j][2]], axis: [0.0, 0.0, z], ref_dir: [1.0, 0.0, 0.0] };
            let plane = SurfaceDef::analytic(SurfaceParams::Plane { frame }).unwrap();
            faces.push(b.add_face(plane, Sense::Same, vec![lp], None));
        }
        b.add_shell(faces, true);
        b.build().unwrap()
    }
}

fn to_segment(p: V2, a: V2, b: V2) -> f64 {
    let (d, v) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
    let t = ((v[0] * d[0] + v[1] * d[1]) / (d[0] * d[0] + d[1] * d[1])).clamp(0.0, 1.0);
    (v[0] - t * d[0]).hypot(v[1] - t * d[1])
}

/// The distance to a polygon, positive outside. The sides in `free` do not count, but close it.
fn to_polygon(p: V2, corners: &[V2], free: &[usize]) -> f64 {
    let n = corners.len();
    let (mut best, mut inside) = (f64::INFINITY, false);
    for i in 0..n {
        let (a, b) = (corners[i], corners[(i + 1) % n]);
        if !free.contains(&i) {
            best = best.min(to_segment(p, a, b));
        }
        inside ^= (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
    }
    if inside {
        -best
    } else {
        best
    }
}

/// An extruded polygon whose upper side bends by `turn` in the middle: out of the material, or into it.
struct Bent {
    turn: f64,
    out: bool,
    degree: usize,
}

const H: f64 = 0.012;

impl Bent {
    fn corners(&self) -> Vec<V2> {
        let y = 0.02 * f64::tan(self.turn / 2.0) * if self.out { 1.0 } else { -1.0 };
        vec![[0.02, -0.01], [0.02, 0.01], [0.0, 0.01 + y], [-0.02, 0.01], [-0.02, -0.01]]
    }

    fn wall(&self) -> Wall {
        let mut corners = self.corners();
        corners.push(corners[0]);
        let ctrl: Vec<V3> =
            chain(&corners, self.degree).iter().flat_map(|p| [0.0, H].map(|z| [p[0], p[1], z])).collect();
        let around = Way::new(self.degree, 5);
        let weights = vec![1.0; around.count()];
        let up = Way { degree: 1, knots: vec![0.0, 0.0, H, H] };
        Wall { around, up, ctrl, weights }
    }

    fn truth(&self, p: V3) -> f64 {
        let side = to_polygon([p[0], p[1]], &self.corners(), &[]);
        let cap = f64::max(-p[2], p[2] - H);
        if side > 0.0 && cap > 0.0 {
            side.hypot(cap)
        } else {
            side.max(cap)
        }
    }
}

/// A chain of corners (radius, height) turned about the z axis, as a spline of rational arcs.
fn turned(corners: &[V2], degree: usize) -> Wall {
    let profile = chain(corners, degree);
    let round: [[f64; 3]; 9] = [
        [1.0, 0.0, 1.0],
        [1.0, 1.0, FRAC_1_SQRT_2],
        [0.0, 1.0, 1.0],
        [-1.0, 1.0, FRAC_1_SQRT_2],
        [-1.0, 0.0, 1.0],
        [-1.0, -1.0, FRAC_1_SQRT_2],
        [0.0, -1.0, 1.0],
        [1.0, -1.0, FRAC_1_SQRT_2],
        [1.0, 0.0, 1.0],
    ];
    Wall {
        around: Way::new(2, 4),
        up: Way::new(degree, corners.len() - 1),
        ctrl: round.iter().flat_map(|c| profile.iter().map(move |p| [p[0] * c[0], p[0] * c[1], p[1]])).collect(),
        weights: round.iter().map(|c| c[2]).collect(),
    }
}

/// The distance to a turned chain with its caps.
fn turned_truth(corners: &[V2], p: V3) -> f64 {
    let mut all = vec![[0.0, corners[0][1]]];
    all.extend_from_slice(corners);
    all.push([0.0, corners[corners.len() - 1][1]]);
    to_polygon([p[0].hypot(p[1]), p[2]], &all, &[all.len() - 1])
}

fn all_faces(body: &Body) -> Vec<FaceIx> {
    body.shells().iter().flat_map(|s| s.faces().to_vec()).collect()
}

/// Every point has its distance and side. Returns how many have no side, and how many feet lie inside the wall.
fn check(body: &Body, points: &[V3], truth: impl Fn(V3) -> f64, silent: impl Fn(V3) -> bool, what: &str) -> [usize; 2] {
    let set = FaceSetTarget::new(body, FrameRef::from_bytes([1; 16]), &all_faces(body)).unwrap();
    let mut n = [0; 2];
    for &p in points {
        let want = truth(p);
        let (f, hit) = set.closest(p, &ProjectionOptions::default()).unwrap().unwrap();
        assert!((hit.distance - want.abs()).abs() < 1e-11, "{what} {p:?}: {:e}, not {want:e}", hit.distance);
        n[1] +=
            usize::from(body.face(f).unwrap().surface().as_nurbs().is_some() && hit.feature == FaceFeature::Interior);
        if want.abs() < 1e-8 {
            continue;
        }
        match set.incidence().signed(p, &hit).unwrap().status {
            SignStatus::Inside => assert!(want < 0.0, "{what} {p:?}: inside, {want:e}"),
            SignStatus::Outside => assert!(want > 0.0, "{what} {p:?}: outside, {want:e}"),
            s => {
                assert!(silent(hit.foot), "{what} {p:?}: {s:?} at {:?}", hit.foot);
                n[0] += 1;
            }
        }
    }
    n
}

/// Feet nearer than this to the end of a bend are there, in metres: the search gives a foot to 1e-9 and the normals
/// ask for the bends within 1e-8 of it.
const SAME: f64 = 1.2e-8;

/// Bends from one that is just seen up to a right angle.
const TURNS: [f64; 6] = [1e-3, 0.1, 1.0, 10.0, 45.0, 90.0];

#[test]
fn a_wall_that_bends_inside_its_face() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for degrees in TURNS {
        for (out, degree) in [(true, 1), (true, 2), (false, 2), (false, 3)] {
            if !out && degrees > 40.0 {
                continue;
            }
            let bent = Bent { turn: degrees.to_radians(), out, degree };
            let body = bent.wall().body();
            let bend = bent.corners()[2];
            let mut points = Vec::new();
            for i in 0..160 {
                let r = [1e-4, 1e-3, 1e-2, 3e-2][i % 4] * rng.next();
                // Every second one in the wedge over the bend, or as near to it.
                let a = if i % 2 == 0 { TAU * rng.next() } else { PI / 2.0 + bent.turn * (rng.next() - 0.5) };
                let r = if i % 8 < 4 { r } else { -r };
                points.push([bend[0] + r * a.cos(), bend[1] + r * a.sin(), H * (1.2 * rng.next() - 0.1)]);
            }
            let what = format!("{degrees} {out} {degree}");
            // Where the bend meets a rim there are three directions that this does not sort out.
            let corners = bent.corners();
            let rim = |x: V3| {
                (x[2].abs() < SAME || (x[2] - H).abs() < SAME)
                    && corners.iter().any(|c| (c[0] - x[0]).hypot(c[1] - x[1]) < SAME)
            };
            let [none, inner] = check(&body, &points, |p| bent.truth(p), rim, &what);
            assert!(none < 40 && inner > 60, "{what}: {none} {inner}");
        }
    }
}

/// Two normals where the surface bends, one where it does not, whatever the knots are.
#[test]
fn the_normals_at_a_bend() {
    for degrees in [0.0, 1e-3, 0.1, 10.0, 90.0] {
        let bent = Bent { turn: f64::to_radians(degrees), out: true, degree: 2 };
        let body = bent.wall().body();
        let bend = bent.corners()[2];
        let hit = FaceHit {
            foot: [bend[0], bend[1], H / 3.0],
            distance: 1e-3,
            face: body.faces().iter().find(|f| f.surface().as_nurbs().is_some()).unwrap().id().clone(),
            uv: [2.0, H / 3.0],
            feature: FaceFeature::Interior,
        };
        let list = Incid::new(&body).unwrap().incident_at(&hit).unwrap();
        if degrees == 0.0 {
            assert!(list.len() == 1 && list[0].normal == [0.0, 1.0, 0.0], "{list:?}");
            continue;
        }
        let [a, b] = list.as_slice() else { panic!("{degrees}: {list:?}") };
        let half = f64::to_radians(degrees) / 2.0;
        for (i, x) in [(a, half.sin()), (b, -half.sin())] {
            let off = (i.normal[0] - x).hypot(i.normal[1] - half.cos());
            assert!(off < 1e-14 && i.angle == PI, "{degrees}: {list:?}");
        }
    }
}

#[test]
fn round_walls_of_arcs() {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let shapes: [&[V2]; 5] = [
        &[[0.01, 0.0], [0.01, 0.02]],
        &[[0.006, 0.0], [0.012, 0.018]],
        &[[0.008, 0.0], [0.015, 0.01], [0.007, 0.02]],
        &[[0.015, 0.0], [0.008, 0.01], [0.013, 0.02]],
        // Bends of 0.1 degree out and 0.001 degree in.
        &[[0.01, 0.0], [0.010_008_726_65, 0.01], [0.01, 0.02], [0.009_991_448_1, 0.03]],
    ];
    for (k, corners) in shapes.iter().enumerate() {
        for degree in [1, 2] {
            let body = turned(corners, degree).body();
            let top = corners[corners.len() - 1][1];
            let mut points = Vec::new();
            for i in 0..200 {
                // Every fourth one straight out from a knot line.
                let a = if i % 4 == 0 { PI / 2.0 * f64::from(i / 4 % 4) } else { TAU * rng.next() };
                let r = 0.025 * rng.next();
                let z =
                    if i % 3 == 0 { corners[i as usize % corners.len()][1] } else { top * (1.4 * rng.next() - 0.2) };
                points.push([r * a.cos(), r * a.sin(), z]);
            }
            // The same where a bend crosses the seam of the wall, an edge at y = 0.
            let bends = &corners[1..corners.len() - 1];
            let seam = |x: V3| x[1].abs() < SAME && bends.iter().any(|c| (c[0] - x[0]).hypot(c[1] - x[2]) < SAME);
            let [none, inner] = check(&body, &points, |p| turned_truth(corners, p), seam, &format!("{k} {degree}"));
            assert!(none < 10 && inner > 60, "{k} {degree}: {none} {inner}");
        }
    }
}
