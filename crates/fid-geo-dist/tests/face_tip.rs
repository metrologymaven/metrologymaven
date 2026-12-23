//! GEO.DIST.FACE.ONE: a pointed cone whose tip vertex is not at the apex of its surface, as writers of
//! exchange files leave it. The face stays on its own nappe; the other one never answers.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../../fid-geo-cad/tests/common/solids.rs"]
mod solids;

use std::f64::consts::{PI, TAU};

use fid_geo_cad::{Body, BodyBuilder, CurveDef, CurveParams, Frame, Sense, SurfaceDef, SurfaceParams};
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
