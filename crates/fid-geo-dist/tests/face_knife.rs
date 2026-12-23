//! GEO.DIST.FACE.INCID: the side beside a knife, an edge where two faces meet at angle 0 or nearly so, as a groove
//! leaves it that runs out tangent to a face, and beside a slit, the other way round.
//!
//! The normals of the two faces cancel at such an edge. The expected side is in closed form.
#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "common/prism.rs"]
mod prism;

use fid_geo_cad::{Body, BodyBuilder, Curve2, CurveDef, CurveParams, FaceIx, Frame, Sense, SurfaceDef, SurfaceParams};
use fid_geo_dist::{FaceFeature, FaceSetTarget, ProjectionOptions, SignStatus};
use fid_geo_nurbs::{Curve, NurbsCurve, NurbsCurveParts, NurbsSurface, NurbsSurfaceParts};
use fid_geo_types::FrameRef;
use prism::{Part, Side};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[derive(Default, Debug, Clone, Copy)]
struct Count {
    right: usize,
    wrong: usize,
    /// Without a side, the foot on an edge or in a face.
    open: usize,
    /// Without a side, the foot in a corner.
    corner: usize,
}

/// How a side leaves the edge: straight, or bent by this angle against its chord.
#[derive(Clone, Copy, Debug)]
enum Bend {
    Not,
    Arc(f64),
    Spline(f64),
}

/// The side of chord `len` whose direction at the edge is turned by the angle, positive towards the other side's
/// chord for a tip and for a slit alike.
fn side(b: Bend, len: f64, slit: bool) -> Side {
    match b {
        Bend::Not => Side::Flat,
        Bend::Arc(a) => Side::Arc(len / 2.0 / a.abs().sin(), (a > 0.0) == slit),
        Bend::Spline(a) => Side::Spline(if slit { 1.0 } else { -1.0 } * a.tan() * len / 2.0),
    }
}

fn turn(b: Bend) -> f64 {
    match b {
        Bend::Not => 0.0,
        Bend::Arc(a) | Bend::Spline(a) => a,
    }
}

/// Two sides of about `size` that meet at the origin at the angle `angle`, material or space between them.
fn knife(size: f64, angle: f64, bends: [Bend; 2], slit: bool) -> Part {
    // The chords open by what the sides are bent.
    let chords = angle + turn(bends[0]) + turn(bends[1]);
    let at = |a: f64| [size * a.cos(), size * a.sin()];
    let sides = bends.map(|b| side(b, size, slit));
    let (up, low) = (at(chords / 2.0), at(-chords / 2.0));
    if slit {
        let [x, y] = up;
        let w = 2.0 * size + y;
        let corners = vec![low, [0.0, 0.0], up, [x, w], [-size, w], [-size, -w], [x, -w]];
        let mut all = vec![Side::Flat; 7];
        all[..2].copy_from_slice(&sides);
        Part { corners, sides: all, off: vec![0.0; 7], cap: 0.0, notch: true }
    } else {
        let corners = vec![up, [0.0, 0.0], low];
        Part { corners, sides: vec![sides[0], sides[1], Side::Flat], off: vec![0.0; 3], cap: 0.0, notch: false }
    }
}

/// Points around the edge at the origin, every second one around its upper end, from 0.1 um to a third of the size.
fn judge(part: &Part, height: f64, size: f64, points: usize) -> Count {
    count(&part.body_at(height), |p| part.outside_at(p, height), height, size, points)
}

fn count(body: &Body, outside: impl Fn([f64; 3]) -> bool, height: f64, size: f64, points: usize) -> Count {
    let all: Vec<FaceIx> = body.shells().iter().flat_map(|s| s.faces().to_vec()).collect();
    let t = FaceSetTarget::new(body, FrameRef::from_bytes([7; 16]), &all).unwrap();
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut c = Count::default();
    for k in 0..points {
        let r = 1e-7 * (size / 3.0 / 1e-7).powf(rng.next());
        // Straight ahead, over a side and any way.
        let a = match k % 8 {
            0 => std::f64::consts::PI,
            1 => std::f64::consts::FRAC_PI_2,
            2 => -std::f64::consts::FRAC_PI_2,
            _ => rng.next() * std::f64::consts::TAU,
        };
        let z = if k % 2 == 0 { height * rng.next() } else { height + r * (2.0 * rng.next() - 1.0) };
        let p = [r * a.cos(), r * a.sin(), z];
        let (_, hit) = t.closest(p, &ProjectionOptions::default()).unwrap().unwrap();
        let s = t.incidence().signed(p, &hit).unwrap();
        let told = match s.status {
            SignStatus::Outside => true,
            SignStatus::Inside => false,
            _ => {
                match hit.feature {
                    FaceFeature::Vertex(_) => c.corner += 1,
                    _ if hit.distance > 2e-8 => c.open += 1,
                    _ => {}
                }
                continue;
            }
        };
        if told == outside(p) || hit.distance < 1e-9 {
            c.right += 1;
        } else {
            c.wrong += 1;
        }
    }
    c
}

const BENDS: [[Bend; 2]; 6] = [
    [Bend::Arc(0.3), Bend::Not],
    [Bend::Not, Bend::Arc(0.3)],
    [Bend::Arc(0.3), Bend::Arc(0.2)],
    [Bend::Arc(0.5), Bend::Arc(-0.2)],
    [Bend::Spline(0.4), Bend::Not],
    [Bend::Spline(0.4), Bend::Arc(0.1)],
];

/// Material and space that run out between two faces, tangent to each other or nearly so. The sine of the angle from
/// which on the normals tell the side is 1e-3.
#[test]
fn faces_that_meet_at_no_angle() {
    let mut out = Vec::new();
    for angle in [0.0, 1e-9, 1e-7, 1e-5, 5e-4, 0.999e-3, 1e-3, 1.001e-3, 2e-3, 1e-2] {
        for bends in BENDS {
            for slit in [false, true] {
                let c = judge(&knife(0.05, angle, bends, slit), 0.03, 0.05, 400);
                // A corner of a cap that has no angle has no side, any other place has.
                if c.wrong + c.open > 0 || c.right < 300 {
                    out.push(format!("{angle} {bends:?} slit {slit}: {c:?}"));
                }
            }
        }
    }
    assert!(out.is_empty(), "{}:\n{}", out.len(), out.join("\n"));
}

/// Two flat faces: only the angle keeps them apart.
#[test]
fn a_flat_wedge() {
    for angle in [1e-5, 1e-4, 5e-4, 0.999e-3, 1.001e-3, 2e-3] {
        for slit in [false, true] {
            let c = judge(&knife(0.05, angle, [Bend::Not; 2], slit), 0.03, 0.05, 400);
            assert!(c.wrong == 0 && c.open == 0, "{angle} slit {slit}: {c:?}");
        }
    }
}

/// From parts of a tenth of a millimetre to half a metre, and knives shorter than the first step into their faces.
#[test]
fn small_and_large_and_short() {
    for (size, height) in [(1e-4, 1e-4), (1e-3, 0.02), (0.5, 0.5), (0.05, 1e-6), (0.05, 5e-7)] {
        for bends in BENDS {
            for slit in [false, true] {
                let c = judge(&knife(size, 0.0, bends, slit), height, size, 200);
                assert!(c.wrong == 0 && c.open == 0, "{size} {height} {bends:?} slit {slit}: {c:?}");
            }
        }
    }
}

/// A blade whose skin is one spline face: its two ends meet in a sharp trailing edge, the seam of the face.
fn blade(height: f64) -> (Body, NurbsCurve) {
    let ctrl = [[0.0, 0.0], [0.02, 0.0], [0.08, -0.03], [0.08, 0.03], [0.02, 0.0], [0.0, 0.0]];
    let knots = [[0.0; 6], [1.0; 6]].concat();
    let curve = |z: f64| {
        let ctrl = ctrl.map(|c| [c[0], c[1], z]).to_vec();
        NurbsCurve::new(NurbsCurveParts { degree: 5, knots: knots.clone(), ctrl, weights: None, periodic: false })
            .unwrap()
    };
    let mut b = BodyBuilder::new([8; 16]);
    let v = [0.0, height].map(|z| b.add_vertex([0.0, 0.0, z], None));
    let rims = [0, 1]
        .map(|k| b.add_edge(Some(CurveDef::nurbs(curve([0.0, height][k])).unwrap()), v[k], v[k], [0.0, 1.0], None));
    let (x, up) = ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
    let line = CurveParams::Line { frame: Frame { origin: [0.0; 3], axis: x, ref_dir: up } };
    let seam = b.add_edge(Some(CurveDef::analytic(line).unwrap()), v[0], v[1], [0.0, height], None);
    let skin = NurbsSurface::new(NurbsSurfaceParts {
        degree_u: 5,
        degree_v: 1,
        knots_u: knots.clone(),
        knots_v: vec![0.0, 0.0, 1.0, 1.0],
        n_u: 6,
        n_v: 2,
        ctrl: ctrl.iter().flat_map(|c| [0.0, height].map(|z| [c[0], c[1], z])).collect(),
        weights: None,
        periodic_u: false,
        periodic_v: false,
    })
    .unwrap();
    let pc = |at, d| Some(Curve2::line(at, d).unwrap());
    let cs = [
        b.add_coedge(rims[0], Sense::Same, pc([0.0, 0.0], [1.0, 0.0]), None),
        b.add_coedge(seam, Sense::Same, pc([1.0, 0.0], [0.0, 1.0 / height]), None),
        b.add_coedge(rims[1], Sense::Reversed, pc([0.0, 1.0], [1.0, 0.0]), None),
        b.add_coedge(seam, Sense::Reversed, pc([0.0, 0.0], [0.0, 1.0 / height]), None),
    ];
    let l = b.add_loop(cs.to_vec(), true, None);
    let mut faces = vec![b.add_face(SurfaceDef::nurbs(skin).unwrap(), Sense::Same, vec![l], None)];
    for (k, rim) in rims.into_iter().enumerate() {
        let (s, z) = ([-1.0, 1.0][k], [0.0, height][k]);
        let c = b.add_coedge(rim, if k == 0 { Sense::Reversed } else { Sense::Same }, None, None);
        let l = b.add_loop(vec![c], true, None);
        let frame = Frame { origin: [0.0, 0.0, z], axis: [0.0, 0.0, s], ref_dir: x };
        let plane = SurfaceDef::analytic(SurfaceParams::Plane { frame }).unwrap();
        faces.push(b.add_face(plane, Sense::Same, vec![l], None));
    }
    b.add_shell(faces, true);
    (b.build().unwrap(), curve(0.0))
}

/// The sharp trailing edge of a blade with one skin.
#[test]
fn a_seam_met_at_no_angle() {
    let (body, curve) = blade(0.03);
    let line: Vec<[f64; 3]> = (0..=20_000).map(|k| curve.eval(f64::from(k) / 20_000.0, 0).unwrap().p).collect();
    let outside = |p: [f64; 3]| {
        let crossed = line.windows(2).filter(|w| {
            let (a, b) = (w[0], w[1]);
            (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1])
        });
        crossed.count() % 2 == 0 || p[2] < 0.0 || p[2] > 0.03
    };
    let c = count(&body, outside, 0.03, 0.05, 2000);
    assert!(c.wrong == 0 && c.open == 0 && c.right > 1500, "{c:?}");
}
