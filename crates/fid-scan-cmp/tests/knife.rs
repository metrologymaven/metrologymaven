//! SCAN.CMP.DEV.PRIM: deviations beside a knife, an edge where two faces of a body meet at angle 0, and beside a slit,
//! the other way round. Their normals cancel there.
//!
//! In a section the two walls leave the origin along +x: the upper one an arc of radius `r`, the lower one flat or
//! an arc of a larger radius. The section is extruded, or turned about an axis parallel to y. The expected value is
//! in closed form: the distance is given with the point, the side by the walls.
#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "../../fid-geo-dist/tests/common/prism.rs"]
mod prism;

use fid_geo_cad::{Body, BodyBuilder, Curve2, CurveDef, CurveParams, FaceIx, Frame, Sense, SurfaceDef, SurfaceParams};
use fid_geo_dist::{FaceSetTarget, Projection, ProjectionOptions};
use fid_geo_types::FrameRef;
use fid_scan_cmp::{deviation, DevParams, DevResult, Method, NoMatchReason, NominalRef};
use prism::{Part, Side};
use std::f64::consts::{FRAC_PI_2, TAU};

const HEIGHT: f64 = 0.018;

/// How far the arc of the upper wall turns.
const TURN: f64 = 0.7;

#[derive(Clone, Copy, Debug)]
struct Knife {
    /// Radius of the upper wall.
    r: f64,
    /// Radius of the lower wall; none when it is flat.
    low: Option<f64>,
    /// Space between the walls and not material.
    slit: bool,
    /// Turned about an axis this far from the edge.
    turned: Option<f64>,
}

const SHAPES: [(f64, Option<f64>); 5] =
    [(0.59, None), (7.7e-3, None), (5.9e-3, None), (5.9e-3, Some(16.8e-3)), (4.7e-3, Some(11.2e-3))];

fn all() -> Vec<Knife> {
    let mut out = Vec::new();
    for (r, low) in SHAPES {
        out.extend([false, true].map(|slit| Knife { r, low, slit, turned: None }));
        if r < 0.1 {
            out.push(Knife { r, low, slit: false, turned: Some(0.0265) });
        }
    }
    out
}

fn on_arc(r: f64, x: f64) -> f64 {
    r - (r * r - x * x).sqrt()
}

impl Knife {
    /// The end of the walls: how far, and how high the upper and the lower one are there.
    fn end(&self) -> [f64; 3] {
        let x = self.r * f64::sin(TURN);
        [x, on_arc(self.r, x), self.low.map_or(0.0, |r| on_arc(r, x))]
    }

    /// The walls are moved by `off`, the lower one first, out of the material.
    fn body(&self, off: [f64; 2]) -> Body {
        if let Some(axis) = self.turned {
            return self.ring(axis, off);
        }
        let [x, y, z] = self.end();
        let w = 3.0 * x;
        let low = |bulge| self.low.map_or(Side::Flat, |r| Side::Arc(r, bulge));
        let part = if self.slit {
            let corners = vec![[x, z], [0.0, 0.0], [x, y], [x, w], [-w, w], [-w, -w], [x, -w]];
            let mut sides = vec![Side::Flat; 7];
            sides[..2].copy_from_slice(&[low(false), Side::Arc(self.r, true)]);
            Part { corners, sides, off: vec![off[0], off[1], 0.0, 0.0, 0.0, 0.0, 0.0], cap: 0.0, notch: true }
        } else {
            let corners = vec![[x, y], [0.0, 0.0], [x, z]];
            let sides = vec![Side::Arc(self.r, false), low(true), Side::Flat];
            Part { corners, sides, off: vec![off[1], off[0], 0.0], cap: 0.0, notch: false }
        };
        part.body_at(HEIGHT)
    }

    /// The material between the walls, closed by a cylinder, as a ring about the z axis whose knife is `m` away
    /// from it. The section's x leads outwards and its y along z.
    fn ring(&self, m: f64, off: [f64; 2]) -> Body {
        let [x, y, z] = self.end();
        let mut b = BodyBuilder::new([6; 16]);
        let (ex, ey, ez) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
        let at = |h: f64| Frame { origin: [0.0, 0.0, h], axis: ez, ref_dir: ex };
        for p in [[m, 0.0], [m + x, y], [m + x, z]] {
            b.add_vertex([p[0], 0.0, p[1]], None);
        }
        let circle =
            |radius: f64, h: f64| Some(CurveDef::analytic(CurveParams::Circle { frame: at(h), radius }).unwrap());
        // The arc in the plane y = 0 that touches the x direction at the knife.
        let seam = |r: f64| {
            let frame = Frame { origin: [m, 0.0, r], axis: ey.map(|c| -c), ref_dir: ez.map(|c| -c) };
            Some(CurveDef::analytic(CurveParams::Circle { frame, radius: r }).unwrap())
        };
        let knife = b.add_edge(circle(m, 0.0), 0, 0, [0.0, TAU], None);
        let top = b.add_edge(circle(m + x, y), 1, 1, [0.0, TAU], None);
        let bottom = b.add_edge(circle(m + x, z), 2, 2, [0.0, TAU], None);
        let up = b.add_edge(seam(self.r), 0, 1, [0.0, TURN], None);
        let frame = Frame { origin: [m + x, 0.0, z], axis: ex, ref_dir: ez };
        let side = Some(CurveDef::analytic(CurveParams::Line { frame }).unwrap());
        let side = b.add_edge(side, 2, 1, [0.0, y - z], None);
        let torus = |r: f64, off: f64| SurfaceParams::Torus { frame: at(r), major_radius: m, minor_radius: r + off };
        let mut faces = Vec::new();
        let mut face = |b: &mut BodyBuilder, s, sense, loops: &[&[(usize, Sense, Option<Curve2>)]]| {
            let loops = loops.iter().enumerate().map(|(k, uses)| {
                let uses = uses.iter().map(|(e, s, pc)| b.add_coedge(*e, *s, pc.clone(), None)).collect();
                b.add_loop(uses, k == 0, None)
            });
            let loops = loops.collect();
            faces.push(b.add_face(SurfaceDef::analytic(s).unwrap(), sense, loops, None));
        };
        use Sense::{Reversed, Same};
        // On a torus the angles round the axis and round the tube, the knife at three quarters of a turn. With the
        // walls off their edges these cannot be derived.
        let round = |turn: f64| Some(Curve2::line([0.0, 0.75 * TAU + turn], [1.0, 0.0]).unwrap());
        let tube = |u: f64| Some(Curve2::line([u, 0.75 * TAU], [0.0, 1.0]).unwrap());
        // Out of the material leads into the upper tube and out of the lower one.
        let uses =
            [(top, Same, round(TURN)), (up, Reversed, tube(TAU)), (knife, Reversed, round(0.0)), (up, Same, tube(0.0))];
        face(&mut b, torus(self.r, -off[1]), Reversed, &[&uses]);
        let uses = [(bottom, Same, None), (side, Same, None), (top, Reversed, None), (side, Reversed, None)];
        face(&mut b, SurfaceParams::Cylinder { frame: at(0.0), radius: m + x }, Same, &[&uses]);
        if let Some(r) = self.low {
            let turn = f64::asin(x / r);
            let low = b.add_edge(seam(r), 0, 2, [0.0, turn], None);
            let uses = [
                (knife, Same, round(0.0)),
                (low, Same, tube(TAU)),
                (bottom, Reversed, round(turn)),
                (low, Reversed, tube(0.0)),
            ];
            face(&mut b, torus(r, off[0]), Same, &[&uses]);
        } else {
            let frame = Frame { origin: [0.0, 0.0, -off[0]], axis: [0.0, 0.0, -1.0], ref_dir: ex };
            face(&mut b, SurfaceParams::Plane { frame }, Same, &[&[(bottom, Reversed, None)], &[(knife, Same, None)]]);
        }
        b.add_shell(faces, true);
        b.build().unwrap()
    }

    /// A place of the section in space, the way along the edge from 0 to 1.
    fn place(&self, p: [f64; 2], along: f64) -> [f64; 3] {
        match self.turned {
            None => [p[0], p[1], along * HEIGHT],
            Some(m) => {
                let (s, c) = (along * TAU).sin_cos();
                [(m + p[0]) * c, (m + p[0]) * s, p[1]]
            }
        }
    }

    /// The place `d` out of the gap between the walls over the place `x` along the upper or the lower one.
    fn over(&self, upper: bool, x: f64, d: f64) -> [f64; 2] {
        let from = |r: f64, d: f64| [(r - d) * f64::sin(x / r), r - (r - d) * f64::cos(x / r)];
        match (upper, self.low) {
            (true, _) => from(self.r, d),
            (false, Some(r)) => from(r, -d),
            (false, None) => [x, -d],
        }
    }

    fn sign(&self) -> f64 {
        if self.slit {
            -1.0
        } else {
            1.0
        }
    }
}

fn target(body: &Body) -> FaceSetTarget<'_> {
    let all: Vec<FaceIx> = body.shells().iter().flat_map(|s| s.faces().to_vec()).collect();
    FaceSetTarget::new(body, FrameRef::from_bytes([7; 16]), &all).unwrap()
}

fn ask(t: &FaceSetTarget<'_>, p: [f64; 3], n: Option<[f64; 3]>, method: Method, degrees: f64) -> DevResult {
    let params = DevParams { method, max_distance: 0.05, max_angle: f64::to_radians(degrees) };
    deviation(p, n, NominalRef::Cad(t), &params).unwrap()
}

const BOTH: [Method; 2] = [Method::Shortest, Method::Normal];
const HEIGHTS: [f64; 5] = [1e-5, 5e-5, 5e-4, 1e-3, 2e-3];
/// Along the edge, in a turned part on its seams too.
const ALONG: [f64; 3] = [0.0, 0.23, 0.81];

fn along(k: &Knife) -> &'static [f64] {
    if k.turned.is_some() {
        &ALONG
    } else {
        &ALONG[1..]
    }
}

/// Every point is over one of the walls, its foot from 20 nm to 0.1 mm beside the edge. Nearer to it than 0.64 um
/// the foot counts as on the edge.
#[test]
fn over_a_wall_of_an_exact_knife() {
    for k in all() {
        let body = k.body([0.0; 2]);
        let t = target(&body);
        for x in [2e-8, 5e-8, 1e-7, 3e-7, 6e-7, 6.3e-7, 6.5e-7, 1e-6, 1e-5, 1e-4] {
            for (d, upper) in HEIGHTS.iter().flat_map(|d| [(*d, false), (*d, true)]) {
                for &a in along(&k) {
                    let (p, foot) = (k.place(k.over(upper, x, d), a), k.place(k.over(upper, x, 0.0), a));
                    // Out of the material, and into it.
                    let n = [0, 1, 2].map(|i| k.sign() * (p[i] - foot[i]) / d);
                    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                    let (n, back) = (n.map(|c| c / len), n.map(|c| -c / len));
                    for m in BOTH {
                        let what = format!("{k:?} upper {upper} x {x:e} d {d:e} at {a} {m:?}");
                        for (normal, degrees) in [(None, 180.0), (Some(n), 10.0), (Some(back), 180.0)] {
                            let DevResult::Valid(v) = ask(&t, p, normal, m, degrees) else {
                                panic!("{what}: {:?}", ask(&t, p, normal, m, degrees))
                            };
                            assert!((v - k.sign() * d).abs() < 1e-9, "{what}: {v:e}");
                        }
                        let turned = ask(&t, p, Some(back), m, 90.0);
                        assert_eq!(turned, DevResult::NoMatch(NoMatchReason::Angle), "{what}");
                    }
                }
            }
        }
    }
}

/// Ahead of the edge there is a side, but no direction along which to measure.
#[test]
fn ahead_of_the_edge() {
    for k in all() {
        let body = k.body([0.0; 2]);
        let t = target(&body);
        for degrees in [90.5, 100.0, 135.0, 180.0, 200.0, 269.5] {
            for (d, &a) in HEIGHTS.iter().flat_map(|d| along(&k).iter().map(move |a| (*d, a))) {
                let what = format!("{k:?} {degrees} {d} {a}");
                let (s, c) = f64::to_radians(degrees).sin_cos();
                let p = k.place([d * c, d * s], a);
                // Along the normals of the walls, and along the edge.
                let zero = k.place([0.0, 0.0], a);
                let up = k.place([0.0, 1.0], a);
                let up = [0, 1, 2].map(|i| up[i] - zero[i]);
                let edge = match k.turned {
                    None => [0.0, 0.0, 1.0],
                    Some(_) => {
                        let (s, c) = (a * TAU + FRAC_PI_2).sin_cos();
                        [c, s, 0.0]
                    }
                };
                for (normal, limit) in [(None, 180.0), (Some(up), 10.0), (Some(up.map(|c| -c)), 10.0)] {
                    let DevResult::Valid(v) = ask(&t, p, normal, Method::Shortest, limit) else { panic!("{what}") };
                    assert!((v - k.sign() * d).abs() < 1e-12, "{what}: {v}");
                }
                assert_eq!(ask(&t, p, Some(edge), Method::Shortest, 80.0), DevResult::NoMatch(NoMatchReason::Angle));
                assert_eq!(ask(&t, p, None, Method::Normal, 180.0), DevResult::NoMatch(NoMatchReason::NoSide));
            }
        }
    }
}

/// Walls off their edge by 0.3 um to 3 um: in a strip of `sqrt(2 d g)` beside the edge a point over a wall has its
/// foot on the edge.
#[test]
fn an_edge_off_its_walls() {
    let mut strip = 0;
    for k in all() {
        for g in [3e-7, 1e-6, 3e-6] {
            // A gap of more than 1e-4 of the diagonal of the vertices is refused.
            let [x, y, _] = k.end();
            if g > 1e-4 * if k.turned.is_some() { x.hypot(y) } else { HEIGHT } {
                continue;
            }
            for off in [[g, 0.0], [-g, 0.0], [0.0, g], [0.0, -g], [g, g], [-g, -g], [g, -g]] {
                // The circles of a turned flat face would need trimming curves that do not exist off the face.
                if k.turned.is_some() && k.low.is_none() && off[0] != 0.0 {
                    continue;
                }
                let body = k.body(off);
                let t = target(&body);
                for d in [2e-4, 5.8e-4, 1e-3, 2e-3] {
                    for i in 1..=12 {
                        let x = f64::from(i) / 6.0 * f64::sqrt(2.0 * d * g);
                        for upper in [false, true] {
                            let p = k.place(k.over(upper, x, d), 0.23);
                            for m in BOTH {
                                let what = format!("{k:?} {off:?} upper {upper} x {x:e} d {d:e} {m:?}");
                                let DevResult::Valid(v) = ask(&t, p, None, m, 180.0) else {
                                    panic!("{what}: {:?}", ask(&t, p, None, m, 180.0))
                                };
                                assert!((v - k.sign() * d).abs() < 3.0 * g, "{what}: {v:e}");
                            }
                            strip += usize::from(i <= 6);
                        }
                    }
                }
            }
        }
    }
    assert!(strip > 7_500, "{strip}");
}

/// Of a body only some faces are compared. With one wall of a knife alone its own normal tells the side, right beside
/// the edge as anywhere else; with both walls the knife does.
#[test]
fn one_wall_of_a_knife_alone() {
    let mut beside = 0;
    for k in all() {
        let body = k.body([0.0; 2]);
        let every: Vec<FaceIx> = body.shells().iter().flat_map(|s| s.faces().to_vec()).collect();
        let only = |faces: &[FaceIx]| FaceSetTarget::new(&body, FrameRef::from_bytes([7; 16]), faces).unwrap();
        let (free, mid) = (ProjectionOptions::default(), 0.5 * k.end()[0]);
        let walls = [false, true].map(|upper| {
            let p = k.place(k.over(upper, mid, 0.0), 0.23);
            let on = |f: &&FaceIx| only(&[**f]).closest(p, &free).unwrap().unwrap().1.distance < 1e-9;
            *every.iter().find(on).unwrap()
        });
        let both = only(&walls);
        for (upper, face) in [(false, walls[0]), (true, walls[1])] {
            let t = only(&[face]);
            for x in [2e-8, 1e-7, 3e-7, 6e-7, 6.5e-7, 1e-6, 1e-5] {
                for d in HEIGHTS.iter().flat_map(|d| [*d, -d]) {
                    for &a in along(&k) {
                        let p = k.place(k.over(upper, x, d), a);
                        for m in BOTH {
                            let what = format!("{k:?} upper {upper} x {x:e} d {d:e} at {a} {m:?}");
                            let DevResult::Valid(v) = ask(&t, p, None, m, 180.0) else {
                                panic!("{what}: {:?}", ask(&t, p, None, m, 180.0))
                            };
                            assert!((v - k.sign() * d).abs() < 1e-9, "{what}: {v:e}");
                            if x < 6.4e-7 {
                                // Behind the one wall is before the other one.
                                let DevResult::Valid(v) = ask(&both, p, None, m, 180.0) else { panic!("{what}: both") };
                                assert!((v - k.sign() * d.abs()).abs() < 1e-9, "{what}: {v:e} with both");
                                beside += usize::from(d < 0.0);
                            }
                        }
                        let Projection::Hit(hit) = t.project_brute(p, &free).unwrap() else { panic!("{p:?}") };
                        let v = hit.signed_distance;
                        assert!((v - k.sign() * d).abs() < 1e-9, "{k:?} upper {upper} x {x:e} d {d:e} at {a}: {v:e}");
                    }
                }
            }
        }
    }
    assert!(beside > 1_000, "{beside}");
}

/// The same where the walls lie off their edge: they cross, or leave a gap between them, but one wall alone does not
/// know of the other.
#[test]
fn one_wall_of_a_knife_off_its_edge_alone() {
    let mut counted = [0; 2];
    for k in all() {
        let [end, up, _] = k.end();
        for (n, g) in [1e-6, 6.7e-6].into_iter().enumerate() {
            // A gap of more than 1e-4 of the diagonal of the vertices is refused.
            if g > 1e-4 * if k.turned.is_some() { end.hypot(up) } else { end.hypot(HEIGHT) } {
                continue;
            }
            for off in [[g, 0.0], [-g, 0.0], [0.0, g], [0.0, -g], [g, g], [-g, -g], [g, -g], [-g, g]] {
                // The circles of a turned flat face would need trimming curves that do not exist off the face.
                if k.turned.is_some() && k.low.is_none() && off[0] != 0.0 {
                    continue;
                }
                let body = k.body(off);
                let every: Vec<FaceIx> = body.shells().iter().flat_map(|s| s.faces().to_vec()).collect();
                let only = |f: FaceIx| FaceSetTarget::new(&body, FrameRef::from_bytes([7; 16]), &[f]).unwrap();
                let free = ProjectionOptions::default();
                for (upper, off) in [(false, off[0]), (true, off[1])] {
                    // The wall itself: `off` out of the material from the place before.
                    let on = k.place(k.over(upper, 0.5 * end, k.sign() * off), 0.23);
                    let near = |f: &&FaceIx| only(**f).closest(on, &free).unwrap().unwrap().1.distance < 1e-9;
                    let t = only(*every.iter().find(near).unwrap());
                    for x in [1e-6, 1e-5, 5e-5, 1e-4, 2e-4, 6e-4, 1e-3, 2e-3, 3e-3] {
                        for d in [2e-5_f64, 5e-5, 5e-4, 1e-3, 2e-3].into_iter().flat_map(|d| [d, -d]) {
                            // Nearer to the edge than about half of this the foot is on it: a border without a side.
                            // The other end of the wall is left out too.
                            if x < 2.0 * f64::sqrt(2.0 * d.abs() * g) || x > 0.9 * end {
                                continue;
                            }
                            let p = k.place(k.over(upper, x, d), 0.23);
                            let want = k.sign() * d - off;
                            let what = format!("{k:?} {off:e} of {g:e} upper {upper} x {x:e} d {d:e}");
                            for m in BOTH {
                                let DevResult::Valid(v) = ask(&t, p, None, m, 180.0) else {
                                    panic!("{what} {m:?}: {:?}", ask(&t, p, None, m, 180.0))
                                };
                                assert!((v - want).abs() < 1e-9, "{what} {m:?}: {v:e} for {want:e}");
                            }
                            let Projection::Hit(hit) = t.project_brute(p, &free).unwrap() else { panic!("{what}") };
                            let v = hit.signed_distance;
                            assert!((v - want).abs() < 1e-9, "{what}: {v:e} for {want:e}");
                            counted[n] += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(counted[0] > 5_000 && counted[1] > 1_000, "{counted:?}");
}
