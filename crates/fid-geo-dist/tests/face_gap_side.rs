//! GEO.DIST.FACE.INCID: the side of a point whose nearest edge lies a little off its faces, as edges of
//! imported parts do.
//!
//! Prisms whose edges and pcurves are exact and whose faces are moved outward or inward. The expected side is
//! that of the moved faces themselves, in closed form: a tip is what lies inside both of its faces, a notch is
//! open where both of its faces are passed.
#![allow(clippy::unwrap_used, clippy::panic, clippy::float_cmp)]

#[path = "common/prism.rs"]
mod prism;

use fid_geo_cad::{Body, BodyBuilder, Curve2, CurveDef, CurveParams, FaceIx, Frame, Sense, SurfaceDef, SurfaceParams};
use fid_geo_dist::{
    FaceSetTarget, FootSide, HitSign, ProjectError, Projection, ProjectionOptions, ProjectionTarget, SignStatus,
    Unanswered,
};
use fid_geo_types::FrameRef;
use prism::{notch, tip, Part, Side, H, L};

const SEED: u64 = 0x9e37_79b9_7f4a_7c15;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq)]
struct Count {
    points: usize,
    /// On the wrong side, and the largest distance of one of them.
    wrong: usize,
    far: f64,
    /// Without a side because they are nearer to the surface than the gap.
    near: usize,
    /// Without a side though farther than that, and the largest distance of one of them.
    open: usize,
    open_far: f64,
    /// Refused, because the edge lies too far off its face.
    lost: usize,
}

/// Points around the edge at the origin; every second one around its upper end.
fn judge(part: &Part, seed: u64, points: usize, reach: f64) -> Count {
    let body = part.body();
    let all: Vec<FaceIx> = body.shells().iter().flat_map(|s| s.faces().to_vec()).collect();
    let set = FaceSetTarget::new(&body, FrameRef::from_bytes([7; 16]), &all).unwrap();
    let gap = part.off.iter().fold(part.cap.abs(), |g, o| g.max(o.abs())) + 1e-9;
    let mut rng = Rng(seed);
    let mut c = Count { points, ..Count::default() };
    for k in 0..points {
        let (r, a) = (reach * rng.next(), rng.next() * std::f64::consts::TAU);
        let z = if k % 2 == 0 { 0.2 * H + 0.6 * H * rng.next() } else { H + reach * (2.0 * rng.next() - 1.0) };
        let p = [r * a.cos(), r * a.sin(), z];
        let h = match set.project(p, &ProjectionOptions::default()) {
            Ok(Projection::Hit(h)) => h,
            // Farther off its face than any edge may be.
            Err(ProjectError::Body(e)) if e.of_the_point() == Some(Unanswered::EdgeOffFace) => {
                c.lost += 1;
                continue;
            }
            x => panic!("{p:?}: {x:?}"),
        };
        let out = match h.sign {
            HitSign::Cad(SignStatus::Outside) => true,
            HitSign::Cad(SignStatus::Inside) => false,
            _ if h.distance <= gap => {
                c.near += 1;
                continue;
            }
            _ => {
                c.open += 1;
                c.open_far = c.open_far.max(h.distance);
                continue;
            }
        };
        if out != part.outside(p) {
            c.wrong += 1;
            c.far = c.far.max(h.distance);
        }
    }
    c
}

/// No point is on the wrong side, and hardly any farther from the surface than the gap is without one.
#[test]
fn the_side_beside_edges_off_their_faces() {
    use Side::{Arc, Flat, Spline};
    // A curved side changes the angle of the tip by a third.
    let arc = |degrees: f64, bulge| Arc(L / 2.0 / (degrees / 3.0).to_radians().sin(), bulge);
    let spline = |degrees: f64, s: f64| Spline(s * L / 2.0 * (degrees / 3.0).to_radians().tan());
    let moves = [(0, 1.0), (0, -1.0), (1, 1.0), (1, -1.0), (2, 1.0), (2, -1.0)];
    for gap in [0.0, 1e-7, 1e-6, 1e-5, 3e-5] {
        let mut sum = Count::default();
        for degrees in [90.0, 30.0, 10.0, 5.0] {
            for sides in [
                [Flat, Flat],
                [arc(degrees, true), Flat],
                [Flat, arc(degrees, false)],
                [Flat, spline(degrees, 1.0)],
                [spline(degrees, -1.0), Flat],
            ] {
                for make in [tip, notch] {
                    // One side moved out of the material or into it, or both.
                    for (which, sign) in moves.into_iter().take(if gap == 0.0 { 1 } else { 6 }) {
                        let mut part = make(degrees, sides);
                        for (s, off) in part.off.iter_mut().take(2).enumerate() {
                            if which == s || which == 2 {
                                *off = sign * gap;
                            }
                        }
                        if let ([Flat, Flat], 2) = (sides, which) {
                            part.cap = sign * gap;
                        }
                        let c = judge(&part, SEED, 60, 3e-3);
                        assert_eq!((c.wrong, c.lost), (0, 0), "{degrees} {sides:?} {gap} {which} {sign}: {c:?}");
                        sum.points += c.points;
                        sum.open += c.open;
                        sum.near += c.near;
                    }
                }
            }
        }
        // One in a hundred of these points is nearer than 30 micrometres to the edge, the largest gap.
        assert!(sum.open * 200 <= sum.points && sum.near * 50 <= sum.points, "{gap}: {sum:?}");
        if gap <= 1e-6 {
            assert!(sum.open + sum.near <= 1, "{gap}: {sum:?}");
        }
    }
}

/// Gaps above the limit of a small part: points that need the edge have no answer, the others the right side.
#[test]
fn faces_that_cross_farther_than_the_limit() {
    let a = 5f64.to_radians();
    for off in [-3e-5, 3e-5] {
        let corners = vec![[0.1 * a.cos(), 0.1 * a.sin()], [0.0, 0.0], [0.1, 0.0]];
        let part = Part { corners, sides: vec![Side::Flat; 3], off: vec![0.0, off, 0.0], cap: 0.0, notch: false };
        let c = judge(&part, SEED, 2000, 3e-3);
        assert!(c.wrong == 0 && c.lost > 0 && c.open * 100 <= c.points, "{off}: {c:?}");
    }
}

/// The prism of the review: a tip of 10 degrees whose lower face lies 10 micrometres inside its edges.
#[test]
fn a_point_over_a_recessed_face_of_a_sharp_tip() {
    let a = 10f64.to_radians();
    for (gap, side) in [(1e-6, 0.1), (1e-5, 0.1), (3e-5, 0.35)] {
        let corners = vec![[side * a.cos(), side * a.sin()], [0.0, 0.0], [side, 0.0]];
        let off = vec![0.0, -gap, 0.0];
        let part = Part { corners, sides: vec![Side::Flat; 3], off, cap: 0.0, notch: false };
        let body = part.body();
        let all: Vec<FaceIx> = body.shells().iter().flat_map(|s| s.faces().to_vec()).collect();
        let set = FaceSetTarget::new(&body, FrameRef::from_bytes([7; 16]), &all).unwrap();
        for p in [[0.2107729146768017e-3, -2.2180040055347265e-3, 51.99961933307833e-3], [0.05, -1e-3, 0.03]] {
            let Projection::Hit(h) = set.project(p, &ProjectionOptions::default()).unwrap() else { panic!() };
            assert_eq!(h.sign, HitSign::Cad(SignStatus::Outside), "{gap} {p:?}");
            assert!((h.signed_distance + p[1]).abs() <= 1.1 * gap, "{gap} {p:?}: {}", h.signed_distance);
        }
    }
}

/// Nearer than the gap a point has no side of record, and a value with a sign tells twice the gap.
#[test]
fn nearer_than_the_gap_no_side_is_sure() {
    let gap = 1e-5;
    let part = Part { off: vec![gap, 0.0, 0.0], ..tip(90.0, [Side::Flat; 2]) };
    let body = part.body();
    let all: Vec<FaceIx> = body.shells().iter().flat_map(|s| s.faces().to_vec()).collect();
    let set = FaceSetTarget::new(&body, FrameRef::from_bytes([7; 16]), &all).unwrap();
    // The foot of the first is on the edge, that of the second inside a face beside it; the others are farther
    // from the surface, or farther from the edge, than the gap.
    for (p, near) in [
        ([-2e-6, -3e-6, 0.03], true),
        ([1.5e-5, -4e-6, 0.03], true),
        ([1.5e-5, -2e-5, 0.03], false),
        ([1e-4, -4e-6, 0.03], false),
    ] {
        let (_, hit) = set.closest(p, &ProjectionOptions::default()).unwrap().unwrap();
        let s = set.incidence().signed(p, &hit).unwrap();
        let (FootSide::Normals(faces) | FootSide::Known { faces, .. }) =
            set.incidence().incident_from(p, &hit).unwrap();
        let told = faces.iter().fold(0.0, |g: f64, i| g.max(i.gap_m));
        assert_eq!(s.status == SignStatus::Undecidable, near, "{p:?}: {s:?}");
        assert_eq!(told > 1.99 * gap && s.bound > 1.99 * gap, near, "{p:?}: {told} {s:?}");
    }
}

/// A point of a plane and its outward normal.
type Plane = ([f64; 3], [f64; 3]);

/// A pyramid on a square of 2 `half`, its tip at the origin, `height` along z, side `f` moved out by `off[f]`.
/// The sides come first, then the base.
fn pyramid(half: f64, height: f64, off: [f64; 4]) -> (Body, Vec<Plane>) {
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross =
        |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let unit = |a: [f64; 3]| a.map(|x| x / dot(a, a).sqrt());
    let base = [[half, half], [-half, half], [-half, -half], [half, -half]];
    let mut at = vec![[0.0; 3]];
    at.extend(base.map(|c| [c[0], c[1], height]));
    let mut b = BodyBuilder::new([6; 16]);
    for p in &at {
        b.add_vertex(*p, None);
    }
    // Edges 0 to 3 lead up from the tip, 4 to 7 run around the base.
    let ends: Vec<(usize, usize)> = (1..5).map(|k| (0, k)).chain((1..5).map(|k| (k, k % 4 + 1))).collect();
    for &(p, q) in &ends {
        let d = sub(at[q], at[p]);
        let side = cross(d, if d[2] == 0.0 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] });
        let frame = Frame { origin: at[p], axis: unit(side), ref_dir: unit(d) };
        let line = CurveDef::analytic(CurveParams::Line { frame }).unwrap();
        b.add_edge(Some(line), p, q, [0.0, dot(d, d).sqrt()], None);
    }
    let mut loops: Vec<Vec<(usize, Sense)>> =
        (0..4).map(|k| vec![((k + 1) % 4, Sense::Same), (4 + k, Sense::Reversed), (k, Sense::Reversed)]).collect();
    loops.push((4..8).map(|k| (k, Sense::Same)).collect());
    let (mut planes, mut faces) = (Vec::new(), Vec::new());
    for (f, edges) in loops.iter().enumerate() {
        let along = |(e, s): (usize, Sense)| {
            let (p, q) = ends[e];
            if s == Sense::Same {
                sub(at[q], at[p])
            } else {
                sub(at[p], at[q])
            }
        };
        let axis = unit(cross(along(edges[0]), along(edges[1])));
        let (x, start) = (unit(along(edges[0])), at[ends[edges[0].0].0]);
        let y = cross(axis, x);
        let move_by = off.get(f).copied().unwrap_or(0.0);
        let origin = std::array::from_fn(|k| start[k] + move_by * axis[k]);
        let mut members = Vec::new();
        for &(e, s) in edges {
            let (p, q) = ends[e];
            let (w, d) = (sub(at[p], start), unit(sub(at[q], at[p])));
            let pc = Curve2::line([dot(w, x), dot(w, y)], [dot(d, x), dot(d, y)]).unwrap();
            members.push(b.add_coedge(e, s, Some(pc), None));
        }
        let lp = b.add_loop(members, true, None);
        let frame = Frame { origin, axis, ref_dir: x };
        faces.push(b.add_face(
            SurfaceDef::analytic(SurfaceParams::Plane { frame }).unwrap(),
            Sense::Same,
            vec![lp],
            None,
        ));
        planes.push((origin, axis));
    }
    b.add_shell(faces, true);
    (b.build().unwrap(), planes)
}

/// The opposite sides of a slender pyramid meet in its tip only. Near the tip the material is thinner than the gap,
/// and the nearest place can be on the far wall.
#[test]
fn faces_that_meet_in_a_vertex_only() {
    let g = 1e-5;
    let mut sum = Count::default();
    for degrees in [5.0f64, 10.0, 30.0, 80.0] {
        let angle = degrees.to_radians();
        for off in [[-g; 4], [g; 4], [-g, 0.0, 0.0, 0.0], [g, 0.0, -g, 0.0], [0.0, g, g, -g]] {
            let (body, planes) = pyramid(0.1 * (angle / 2.0).tan(), 0.1, off);
            let all: Vec<FaceIx> = body.shells().iter().flat_map(|s| s.faces().to_vec()).collect();
            let set = FaceSetTarget::new(&body, FrameRef::from_bytes([7; 16]), &all).unwrap();
            let mut rng = Rng(SEED);
            for k in 0..1000 {
                let mut c = || 2.0 * rng.next() - 1.0;
                // Beside two opposite sides, near the tip, and all around it.
                let p = match k % 2 {
                    0 => [2e-4 * c(), 1e-5 * c(), 4e-4 * (1.0 + c())],
                    _ => [5e-4 * c(), 5e-4 * c(), 5e-4 * c()],
                };
                sum.points += 1;
                let Ok(Projection::Hit(h)) = set.project(p, &ProjectionOptions::default()) else { panic!("{p:?}") };
                let out = planes.iter().any(|(o, n)| (0..3).map(|k| (p[k] - o[k]) * n[k]).sum::<f64>() > 0.0);
                match h.sign {
                    HitSign::Cad(s @ (SignStatus::Outside | SignStatus::Inside)) => {
                        assert_eq!(s == SignStatus::Outside, out, "{degrees} {off:?} {p:?}: {h:?}");
                    }
                    _ if h.distance <= g => sum.near += 1,
                    _ => sum.open += 1,
                }
            }
        }
    }
    // All of these points are within a millimetre of a tip whose edges are 10 micrometres off.
    assert!(sum.open * 40 <= sum.points, "{sum:?}");
}

/// Sides that bend much within the reach of the gap: the planes at the edge do not tell where such a wall is.
#[test]
fn strongly_bent_sides_open_faster_than_their_planes() {
    let gap = 5e-6;
    let mut sum = Count::default();
    for degrees in [5.0f64, 10.0, 30.0] {
        for r in [0.5e-3, 1e-3, 2e-3, 5e-3] {
            for bent in [[true, true], [true, false], [false, true]] {
                // Both corners beside the tip at a distance of r, where such an arc has turned by 30 degrees.
                let a = (degrees + 30.0 * bent.iter().filter(|b| **b).count() as f64).to_radians();
                let corners = vec![[r * a.cos(), r * a.sin()], [0.0, 0.0], [r, 0.0]];
                let mut sides = vec![Side::Flat; 3];
                for (s, b) in sides.iter_mut().zip(bent) {
                    if b {
                        *s = Side::Arc(r, false);
                    }
                }
                for off in [[gap, 0.0, 0.0], [0.0, -gap, 0.0], [-gap, -gap, 0.0], [gap, gap, 0.0]] {
                    let part = Part {
                        corners: corners.clone(),
                        sides: sides.clone(),
                        off: off.to_vec(),
                        cap: 0.0,
                        notch: false,
                    };
                    let c = judge(&part, SEED, 400, 0.4 * r);
                    assert_eq!((c.wrong, c.lost), (0, 0), "{degrees} {r} {bent:?} {off:?}: {c:?}");
                    sum.points += c.points;
                    sum.open += c.open;
                }
            }
        }
    }
    assert!(sum.open * 200 <= sum.points, "{sum:?}");
}
