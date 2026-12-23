//! GEO.DIST.FACE.ONE: a pointed cone whose tip vertex is not at the apex of its surface, as writers of
//! exchange files leave it. The face stays on its own nappe; the other one never answers.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../../fid-geo-cad/tests/common/solids.rs"]
mod solids;

use std::f64::consts::{PI, TAU};

use fid_geo_cad::{Body, BodyBuilder, Curve2, CurveDef, CurveParams, Frame, Sense, SurfaceDef, SurfaceParams};
use fid_geo_dist::{BodyTarget, HitSign, Projection, ProjectionOptions, ProjectionTarget, SignStatus};
use fid_geo_types::FrameRef;
use solids::{metres, turns, Place, Rng, Shape, IDENTITY, SKEW};

/// Where the tip vertex is (mm in the part's frame, the apex being at height `h` on z).
#[derive(Debug, Clone, Copy)]
enum Tip {
    /// This far above the apex on the axis. The seam is the generator as far as it comes nearest to the tip.
    Up(f64),
    /// The seam is the generator, and goes on past the apex by this much.
    Along(f64),
}

/// A pointed cone on z, radius `r` at 0 and height `h`. `other`: the frame of the surface is on the far
/// nappe, so that the face lies where the radius of the surface is negative.
fn cone(at: Place, r: f64, h: f64, tip: Tip, other: bool) -> Body {
    let mut b = BodyBuilder::new([9; 16]);
    let slant = r.hypot(h);
    let top = match tip {
        Tip::Up(d) => [0.0, 0.0, h + d],
        Tip::Along(d) => [-r / slant * d, 0.0, h + h / slant * d],
    };
    let run = [-r / slant, 0.0, h / slant];
    let len = (top[0] - r) * run[0] + top[2] * run[2];
    let frame = |o: [f64; 3], axis: [f64; 3], x: [f64; 3]| Frame {
        origin: metres(at.point(o)),
        axis: at.dir(axis),
        ref_dir: at.dir(x),
    };
    let (up, down, x) = ([0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0]);
    let v0 = b.add_vertex(metres(at.point([r, 0.0, 0.0])), None);
    let v1 = b.add_vertex(metres(at.point(top)), None);
    let rim = CurveDef::analytic(CurveParams::Circle { frame: frame([0.0; 3], up, x), radius: r / 1000.0 }).unwrap();
    let rim = b.add_edge(Some(rim), v0, v0, [0.0, TAU], None);
    let line = CurveParams::Line { frame: frame([r, 0.0, 0.0], [0.0, 1.0, 0.0], run) };
    let seam = b.add_edge(Some(CurveDef::analytic(line).unwrap()), v0, v1, [0.0, len / 1000.0], None);
    let c = b.add_coedge(rim, Sense::Reversed, None, None);
    let l = b.add_loop(vec![c], true, None);
    let plane = SurfaceDef::analytic(SurfaceParams::Plane { frame: frame([0.0; 3], down, x) }).unwrap();
    let bottom = b.add_face(plane, Sense::Same, vec![l], None);
    let cs =
        [(rim, Sense::Same), (seam, Sense::Same), (seam, Sense::Reversed)].map(|(e, s)| b.add_coedge(e, s, None, None));
    let l = b.add_loop(cs.to_vec(), true, None);
    let (o, axis) = if other { ([0.0, 0.0, 2.0 * h], up) } else { ([0.0; 3], down) };
    let half_angle = (r / h).atan();
    let s = SurfaceParams::Cone { frame: frame(o, axis, x), radius: r / 1000.0, half_angle };
    let side = b.add_face(SurfaceDef::analytic(s).unwrap(), Sense::Same, vec![l], None);
    b.add_shell(vec![bottom, side], true);
    b.build().unwrap()
}

/// What is wrong at `l`, if anything: the distance by more than the tip is off, or the side.
fn fault(shape: Shape, at: Place, t: &BodyTarget<'_>, l: [f64; 3], off: f64) -> Option<String> {
    let want = shape.sdf(l);
    let hit = match t.project(metres(at.point(l)), &ProjectionOptions::default()) {
        Ok(Projection::Hit(hit)) => hit,
        other => return Some(format!("{l:?}: {other:?}, exact {want}")),
    };
    let side = match hit.sign {
        HitSign::Cad(SignStatus::Inside) => want < off,
        HitSign::Cad(SignStatus::Outside) => want > -off,
        // Where the tip answers there is no side, and none is said.
        _ => want > -off && l[2] > 0.0,
    };
    ((hit.distance * 1e3 - want.abs()).abs() > off + 1e-6 || !side).then(|| format!("{l:?}: {hit:?}, exact {want}"))
}

/// Tips from 10 um short of the apex to 10 um past it, sharp and flat cones, both frames, turned.
#[test]
fn a_tip_beside_the_apex_leaves_the_far_nappe_out() {
    let mut rng = Rng::new("tips");
    let mut out = Vec::new();
    let mut asked = 0;
    for (r, h) in [(50.0, 50.0), (5.0, 60.0), (40.0, 4.0)] {
        let shape = Shape::Cone(r, 0.0, h);
        for d in [0.0, 1e-6, 1e-5, 2e-5, 1e-4, 1e-3, 3e-3, 1e-2] {
            for tip in [Tip::Up(d), Tip::Up(-d), Tip::Along(d), Tip::Along(-d)] {
                for other in [false, true] {
                    for at in [IDENTITY, SKEW].into_iter().chain(turns(3)) {
                        let body = cone(at, r, h, tip, other);
                        let t = BodyTarget::new(&body, FrameRef::from_bytes([7; 16])).unwrap();
                        let mut ask = vec![[5.0, 0.0, h + 5.0], [2.0, 1.0, h + 3.0], [0.0, 0.0, h + 1.0]];
                        ask.extend((0..40).map(|k| {
                            let (a, w) = (rng.within(0.0, 2.0 * PI), if k % 2 == 0 { 1.5 * r } else { 0.2 * r });
                            let rho = rng.within(0.0, w);
                            let z = if k % 2 == 0 { rng.within(-0.5, 2.5) } else { rng.within(0.8, 1.3) };
                            [rho * a.cos(), rho * a.sin(), z * h]
                        }));
                        for l in ask {
                            asked += 1;
                            if let Some(f) = fault(shape, at, &t, l, 2.0 * d) {
                                out.push(format!("r {r} h {h} {tip:?} {other} {at:?} {f}"));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(out.is_empty(), "{} of {asked} wrong, first {}", out.len(), out[0]);
}

/// A face on both nappes, from one rim through the apex to the other, still answers on both, whichever
/// is the longer.
#[test]
fn a_face_on_both_nappes_keeps_both() {
    for (low, high) in [(30.0, 30.0), (30.0, 1.0), (0.05, 30.0)] {
        for at in [IDENTITY, SKEW].into_iter().chain(turns(5)) {
            let mut b = BodyBuilder::new([9; 16]);
            let frame = |z: f64, axis: [f64; 3], x: [f64; 3]| Frame {
                origin: metres(at.point([0.0, 0.0, z])),
                axis: at.dir(axis),
                ref_dir: at.dir(x),
            };
            // Half-angle 45 degrees: the radius is the height.
            let (up, x) = ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
            let v = [-low, high].map(|z| b.add_vertex(metres(at.point([z, 0.0, z])), None));
            let rims = [0, 1].map(|k| {
                let z = [-low, high][k];
                let c = CurveParams::Circle { frame: frame(z, up, [z.signum(), 0.0, 0.0]), radius: z.abs() / 1000.0 };
                b.add_edge(Some(CurveDef::analytic(c).unwrap()), v[k], v[k], [0.0, TAU], None)
            });
            let s = 0.5f64.sqrt();
            let line = CurveParams::Line { frame: frame(0.0, [0.0, 1.0, 0.0], [s, 0.0, s]) };
            let ends = [-low, high].map(|z| z / s / 1000.0);
            let seam = b.add_edge(Some(CurveDef::analytic(line).unwrap()), v[0], v[1], ends, None);
            let cs = [(rims[0], Sense::Same), (seam, Sense::Same), (rims[1], Sense::Reversed), (seam, Sense::Reversed)]
                .map(|(e, s)| b.add_coedge(e, s, None, None));
            let l = b.add_loop(cs.to_vec(), true, None);
            let cone = SurfaceParams::Cone { frame: frame(5.0, up, x), radius: 0.005, half_angle: PI / 4.0 };
            let f = b.add_face(SurfaceDef::analytic(cone).unwrap(), Sense::Same, vec![l], None);
            b.add_shell(vec![f], false);
            let body = b.build().unwrap();
            let t = BodyTarget::new(&body, FrameRef::from_bytes([7; 16])).unwrap();
            for z in [-0.6 * low, 0.6 * high] {
                let p = [0.0, z.abs() + 0.01, z];
                let hit = match t.project(metres(at.point(p)), &ProjectionOptions::default()) {
                    Ok(Projection::Hit(hit)) => hit,
                    other => panic!("{low} {high} {at:?} {z}: {other:?}"),
                };
                assert!((hit.distance * 1e3 - 0.01 * s).abs() < 1e-6, "{low} {high} {at:?} {z}: {hit:?}");
            }
        }
    }
}

/// Part of a pointed cone on z: the angle `turn` from the x axis, between two walls through the axis.
#[derive(Debug, Clone, Copy)]
struct Slice {
    r: f64,
    h: f64,
    turn: f64,
}

impl Slice {
    /// Distance in the half plane from the triangle `(0, 0), (r, 0), (0, h)`, from its slope, and whether it holds.
    fn plane(self, x: f64, z: f64) -> (f64, f64, bool) {
        let to = |a: [f64; 2], b: [f64; 2]| {
            let (d, q) = ([b[0] - a[0], b[1] - a[1]], [x - a[0], z - a[1]]);
            let t = ((q[0] * d[0] + q[1] * d[1]) / (d[0] * d[0] + d[1] * d[1])).clamp(0.0, 1.0);
            (q[0] - t * d[0]).hypot(q[1] - t * d[1])
        };
        let slope = to([self.r, 0.0], [0.0, self.h]);
        let within = x >= 0.0 && z >= 0.0 && x / self.r + z / self.h <= 1.0;
        let rest = to([0.0, 0.0], [self.r, 0.0]).min(to([0.0, 0.0], [0.0, self.h]));
        (if within { 0.0 } else { slope.min(rest) }, slope, within)
    }

    /// The exact signed distance (mm), negative in the material.
    fn sdf(self, l: [f64; 3]) -> f64 {
        let rho = l[0].hypot(l[1]);
        let a = l[1].atan2(l[0]).rem_euclid(TAU);
        let between = a <= self.turn;
        let (_, slope, below) = self.plane(rho, l[2]);
        // The slope: of a point beside the slice the nearest generator is an edge of a wall.
        let mut far = if between { slope } else { f64::INFINITY };
        // The bottom.
        if between && rho <= self.r {
            far = far.min(l[2].abs());
        }
        // The walls, with the edges of the others.
        for w in [0.0, self.turn] {
            let (along, off) = (l[0] * w.cos() + l[1] * w.sin(), l[1] * w.cos() - l[0] * w.sin());
            far = far.min(self.plane(along, l[2]).0.hypot(off));
        }
        // The rim.
        if between {
            far = far.min((rho - self.r).hypot(l[2]));
        }
        if between && below {
            -far
        } else {
            far
        }
    }

    /// The body, its tip this far past the apex along the axis (`along`: the way of the first wall's edge).
    fn body(self, at: Place, past: f64, along: bool) -> Body {
        let Slice { r, h, turn } = self;
        let mut b = BodyBuilder::new([9; 16]);
        let slant = r.hypot(h);
        let tip = if along { [-r / slant * past, 0.0, h + h / slant * past] } else { [0.0, 0.0, h + past] };
        let frame = |o: [f64; 3], axis: [f64; 3], x: [f64; 3]| Frame {
            origin: metres(at.point(o)),
            axis: at.dir(axis),
            ref_dir: at.dir(x),
        };
        let (c, s) = (turn.cos(), turn.sin());
        let ends = [[r, 0.0, 0.0], [r * c, r * s, 0.0]];
        let [o, a, z, t] = [[0.0; 3], ends[0], ends[1], tip].map(|p| b.add_vertex(metres(at.point(p)), None));
        let line = |from: [f64; 3], to: [f64; 3], end: [f64; 3]| {
            let d = [0, 1, 2].map(|i| to[i] - from[i]);
            let len = d.iter().map(|x| x * x).sum::<f64>().sqrt();
            let d = d.map(|x| x / len);
            let across = if d[0].abs() < 0.9 { [0.0, d[2], -d[1]] } else { [-d[2], 0.0, d[0]] };
            let n = across.iter().map(|x| x * x).sum::<f64>().sqrt();
            let reach = (0..3).map(|i| (end[i] - from[i]) * d[i]).sum::<f64>();
            let f = frame(from, across.map(|x| x / n), d);
            (Some(CurveDef::analytic(CurveParams::Line { frame: f }).unwrap()), [0.0, reach / 1000.0])
        };
        let (up, down, x) = ([0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0]);
        let arc = CurveParams::Circle { frame: frame([0.0; 3], up, x), radius: r / 1000.0 };
        let arc = b.add_edge(Some(CurveDef::analytic(arc).unwrap()), a, z, [0.0, turn], None);
        let edge = |b: &mut BodyBuilder, from, to, (curve, range)| b.add_edge(curve, from, to, range, None);
        let apex = [0.0, 0.0, h];
        let oa = edge(&mut b, o, a, line([0.0; 3], ends[0], ends[0]));
        let oz = edge(&mut b, o, z, line([0.0; 3], ends[1], ends[1]));
        let ot = edge(&mut b, o, t, line([0.0; 3], apex, tip));
        let (yes, no) = (Sense::Same, Sense::Reversed);
        let half_angle = (r / h).atan();
        let cone = SurfaceParams::Cone { frame: frame([0.0; 3], down, x), radius: r / 1000.0, half_angle };
        let plane = |o, axis, x| SurfaceParams::Plane { frame: frame(o, axis, x) };
        let (floor, front, back) =
            (plane([0.0; 3], down, x), plane([0.0; 3], [0.0, -1.0, 0.0], x), plane([0.0; 3], [-s, c, 0.0], up));
        // The edges of the slope are generators as far as they come nearest to the tip.
        let at_ = edge(&mut b, a, t, line(ends[0], apex, tip));
        let zt = edge(&mut b, z, t, line(ends[1], apex, tip));
        let faces = vec![
            (cone, vec![(arc, yes), (zt, yes), (at_, no)]),
            (floor, vec![(oz, yes), (arc, no), (oa, no)]),
            (front, vec![(oa, yes), (at_, yes), (ot, no)]),
            (back, vec![(ot, yes), (zt, no), (oz, no)]),
        ];
        let faces = faces
            .into_iter()
            .map(|(surface, edges)| {
                let cs = edges.into_iter().map(|(e, s)| b.add_coedge(e, s, None, None)).collect();
                let l = b.add_loop(cs, true, None);
                b.add_face(SurfaceDef::analytic(surface).unwrap(), Sense::Same, vec![l], None)
            })
            .collect();
        b.add_shell(faces, true);
        b.build().unwrap()
    }
}

/// Half, quarter and thin slices: on the side of the tip the slope answers with its own nappe or not at all.
#[test]
fn a_slice_of_a_cone_keeps_its_side_at_the_tip() {
    let mut rng = Rng::new("slices");
    let (mut out, mut asked) = (Vec::new(), 0);
    for turn in [PI, PI / 2.0, PI / 18.0] {
        for (r, h) in [(50.0, 50.0), (5.0, 60.0), (40.0, 4.0)] {
            let shape = Slice { r, h, turn };
            for past in [0.0, 1e-6, 1e-5, 2e-5, 1e-4, 1e-3, 3e-3, 1e-2, -1e-6, -1e-5, -2e-5, -1e-4, -1e-3, -1e-2] {
                for along in [false, true] {
                    for at in [IDENTITY, SKEW].into_iter().chain(turns(1)) {
                        let body = shape.body(at, past, along);
                        let t = BodyTarget::new(&body, FrameRef::from_bytes([7; 16])).unwrap();
                        let mut ask = vec![[5.0, 3.0, h + 10.0], [-1.0, -2.0, h + 1.0], [0.0, 0.0, h + 2.0]];
                        ask.extend((0..40).map(|k| {
                            let w = [1.5 * r, 0.1 * r][k % 2];
                            let z = if k % 2 == 0 { rng.within(-0.5, 1.5) } else { rng.within(0.9, 1.1) };
                            let a = rng.within(0.0, TAU);
                            let rho = rng.within(0.0, w);
                            [rho * a.cos(), rho * a.sin(), z * h]
                        }));
                        for l in ask {
                            let want = shape.sdf(l);
                            let off = 2.0 * past.abs() + 1e-6;
                            asked += 1;
                            let hit = t.project(metres(at.point(l)), &ProjectionOptions::default());
                            let tip = l[0].hypot(l[1]).hypot(l[2] - h);
                            let right = match &hit {
                                Ok(Projection::Hit(hit)) if (hit.distance * 1e3 - want.abs()).abs() > off => false,
                                Ok(Projection::Hit(hit)) => match hit.sign {
                                    HitSign::Cad(SignStatus::Inside) => want < off,
                                    HitSign::Cad(SignStatus::Outside) => want > -off,
                                    // Only where the tip is nearest there is no side.
                                    _ => (tip - want.abs()).abs() <= off,
                                },
                                // An edge farther off the slope than the limit for a part of this size is refused.
                                Err(e) => past.abs() == 1e-2 && format!("{e:?}").contains("Mapping"),
                                _ => false,
                            };
                            if !right {
                                out.push(format!("{shape:?} {past} {along} {at:?} {l:?}: exact {want}, {hit:?}"));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(out.is_empty(), "{} of {asked} wrong:\n{}", out.len(), out.join("\n"));
}

/// A cone cut off beside its apex: the small rim a little before it, or past it on the other nappe. With a long part
/// past it, the one face of both is outward on neither or wrong on one, and nothing is said of the side.
#[test]
fn a_rim_beside_the_apex_does_not_turn_the_side() {
    let mut rng = Rng::new("rims");
    let (mut out, mut asked) = (Vec::new(), 0);
    let (yes, no) = (Sense::Same, Sense::Reversed);
    for (r, h) in [(50.0, 50.0), (5.0, 60.0), (40.0, 4.0)] {
        for small in [5e-4, 5e-5, 5e-3, -5e-4, -5e-5, -5e-3, -0.1, -0.02 * r, -r] {
            for at in [IDENTITY, SKEW].into_iter().chain(turns(3)) {
                let mut b = BodyBuilder::new([9; 16]);
                let frame = |z: f64, axis: [f64; 3], x: [f64; 3]| Frame {
                    origin: metres(at.point([0.0, 0.0, z])),
                    axis: at.dir(axis),
                    ref_dir: at.dir(x),
                };
                let (up, down, x) = ([0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0]);
                // The radius falls to `small`, below 0 on the other nappe.
                let top = h - small * h / r;
                let rims = [(r, 0.0), (small, top)].map(|(rho, z): (f64, f64)| {
                    let v = b.add_vertex(metres(at.point([rho, 0.0, z])), None);
                    let c = CurveParams::Circle {
                        frame: frame(z, up, [rho.signum(), 0.0, 0.0]),
                        radius: rho.abs() / 1000.0,
                    };
                    (v, b.add_edge(Some(CurveDef::analytic(c).unwrap()), v, v, [0.0, TAU], None))
                });
                let len = (r - small).hypot(top);
                let f = Frame {
                    origin: metres(at.point([r, 0.0, 0.0])),
                    axis: at.dir([0.0, 1.0, 0.0]),
                    ref_dir: at.dir([(small - r) / len, 0.0, top / len]),
                };
                let line = CurveDef::analytic(CurveParams::Line { frame: f }).unwrap();
                let seam = b.add_edge(Some(line), rims[0].0, rims[1].0, [0.0, len / 1000.0], None);
                let cone =
                    SurfaceParams::Cone { frame: frame(0.0, down, x), radius: r / 1000.0, half_angle: (r / h).atan() };
                let faces = [
                    (SurfaceParams::Plane { frame: frame(0.0, down, x) }, vec![(rims[0].1, no)]),
                    (cone, vec![(rims[0].1, yes), (seam, yes), (rims[1].1, no), (seam, no)]),
                    (SurfaceParams::Plane { frame: frame(top, up, x) }, vec![(rims[1].1, yes)]),
                ];
                let faces = faces
                    .into_iter()
                    .map(|(surface, edges)| {
                        let cs = edges.into_iter().map(|(e, s)| b.add_coedge(e, s, None, None)).collect();
                        let l = b.add_loop(cs, true, None);
                        b.add_face(SurfaceDef::analytic(surface).unwrap(), Sense::Same, vec![l], None)
                    })
                    .collect();
                b.add_shell(faces, true);
                let body = b.build().unwrap();
                let t = BodyTarget::new(&body, FrameRef::from_bytes([7; 16])).unwrap();
                for k in 0..60 {
                    let w = [1.5 * r, 0.1 * r, 0.002 * r][k % 3];
                    let z = [rng.within(-0.5, 1.5), rng.within(0.9, 1.1), rng.within(0.999, 1.001)][k % 3];
                    let (a, rho) = (rng.within(0.0, TAU), rng.within(0.0, w));
                    asked += 1;
                    let off = 2.0 * small.abs() * (h / r).max(1.0);
                    let l = [rho * a.cos(), rho * a.sin(), z * h];
                    if small <= -0.02 * r {
                        let hit = match t.project(metres(at.point(l)), &ProjectionOptions::default()) {
                            Ok(Projection::Hit(hit)) => hit,
                            other => panic!("{other:?}"),
                        };
                        // The planes alone have a side.
                        let flat = hit.entity_id != 1;
                        if !flat && matches!(hit.sign, HitSign::Cad(SignStatus::Inside | SignStatus::Outside)) {
                            out.push(format!("r {r} h {h} {small} {at:?} {l:?} {hit:?}"));
                        }
                    } else if let Some(f) = fault(Shape::Cone(r, 0.0, h), at, &t, l, off) {
                        out.push(format!("r {r} h {h} {small} {at:?} {f}"));
                    }
                }
            }
        }
    }
    assert!(out.is_empty(), "{} of {asked} wrong:\n{}", out.len(), out.join("\n"));
}

/// A tiny rim as far past the apex as it is wide, with its trim curve as a file gives it: not turned by the half
/// turn between the two nappes, so that it leads to the place opposite on the surface.
#[test]
fn a_rim_past_the_apex_whose_trim_curve_is_not_turned() {
    let mut rng = Rng::new("opposite");
    let (mut out, mut asked) = (Vec::new(), 0);
    let (yes, no) = (Sense::Same, Sense::Reversed);
    // Half-angle 45 degrees: the radius of the surface is the height below the apex at `h`.
    let h = 60.0;
    for small in [5e-5, 2e-4, 4e-4, 4.9e-4, 5.1e-4, 7e-4, 2e-3] {
        for at in [IDENTITY, SKEW].into_iter().chain(turns(3)) {
            let mut b = BodyBuilder::new([9; 16]);
            let frame = |z: f64, axis: [f64; 3], x: [f64; 3]| Frame {
                origin: metres(at.point([0.0, 0.0, z])),
                axis: at.dir(axis),
                ref_dir: at.dir(x),
            };
            let (up, down, x) = ([0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0]);
            let top = h + small;
            let rims = [(h, 0.0), (small, top)].map(|(rho, z)| {
                let v = b.add_vertex(metres(at.point([rho, 0.0, z])), None);
                let c = CurveParams::Circle { frame: frame(z, up, x), radius: rho / 1000.0 };
                (v, b.add_edge(Some(CurveDef::analytic(c).unwrap()), v, v, [0.0, TAU], None))
            });
            let len = (h - small).hypot(top);
            let line = Frame {
                origin: metres(at.point([h, 0.0, 0.0])),
                axis: at.dir([0.0, 1.0, 0.0]),
                ref_dir: at.dir([(small - h) / len, 0.0, top / len]),
            };
            let line = CurveDef::analytic(CurveParams::Line { frame: line }).unwrap();
            let seam = b.add_edge(Some(line), rims[0].0, rims[1].0, [0.0, len / 1000.0], None);
            // The axis of the surface leads down, so its angle runs against that of the rims.
            let cone = SurfaceParams::Cone { frame: frame(0.0, down, x), radius: h / 1000.0, half_angle: PI / 4.0 };
            let trim = |o, d| Some(Curve2::line(o, d).unwrap());
            let run = [0.0, -top / len];
            let cs = [
                (rims[0].1, yes, trim([TAU, 0.0], [-1.0, 0.0])),
                (seam, yes, trim([0.0, 0.0], run)),
                (rims[1].1, no, trim([TAU, -top / 1000.0], [-1.0, 0.0])),
                (seam, no, trim([TAU, 0.0], run)),
            ];
            let mut face = |surface, cs: Vec<(_, _, Option<Curve2>)>| {
                let cs = cs.into_iter().map(|(e, s, p)| b.add_coedge(e, s, p, None)).collect();
                let l = b.add_loop(cs, true, None);
                b.add_face(SurfaceDef::analytic(surface).unwrap(), Sense::Same, vec![l], None)
            };
            let faces = vec![
                face(SurfaceParams::Plane { frame: frame(0.0, down, x) }, vec![(rims[0].1, no, None)]),
                face(cone, cs.to_vec()),
                face(SurfaceParams::Plane { frame: frame(top, up, x) }, vec![(rims[1].1, yes, None)]),
            ];
            b.add_shell(faces, true);
            let body = b.build().unwrap();
            let t = BodyTarget::new(&body, FrameRef::from_bytes([7; 16])).unwrap();
            for k in 0..120 {
                let (a, w) = (rng.within(0.0, TAU), [1.5 * h, 0.1 * h][k % 2]);
                let (rho, z) = (rng.within(0.0, w), [rng.within(-0.5, 1.5), rng.within(0.9, 1.1)][k % 2]);
                asked += 1;
                let l = [rho * a.cos(), rho * a.sin(), z * h];
                if let Some(f) = fault(Shape::Cone(h, 0.0, h), at, &t, l, 4.0 * small) {
                    out.push(format!("rim {small} {at:?} {f}"));
                }
            }
        }
    }
    assert!(out.is_empty(), "{} of {asked} wrong:\n{}", out.len(), out.join("\n"));
}
