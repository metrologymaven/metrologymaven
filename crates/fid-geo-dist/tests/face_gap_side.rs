//! GEO.DIST.FACE.INCID: the side of a point whose nearest edge lies a little off its faces, as edges of
//! imported parts do.
//!
//! Prisms whose edges and pcurves are exact and whose faces are moved outward or inward. The expected side is
//! that of the moved faces themselves, in closed form: a tip is what lies inside both of its faces, a notch is
//! open where both of its faces are passed.
#![allow(clippy::unwrap_used, clippy::panic, clippy::float_cmp)]

#[path = "common/prism.rs"]
mod prism;

use fid_geo_cad::FaceIx;
use fid_geo_dist::{
    FaceSetTarget, HitSign, ProjectError, Projection, ProjectionOptions, ProjectionTarget, SignStatus, Unanswered,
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
    /// On the other side, but nearer to the surface than the gap: there the faces and the edges do not agree on
    /// where the surface is.
    near: usize,
    /// Without a side, and the largest distance of one of them.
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
            _ => {
                c.open += 1;
                c.open_far = c.open_far.max(h.distance);
                continue;
            }
        };
        if out != part.outside(p) && h.distance <= gap {
            c.near += 1;
        } else if out != part.outside(p) {
            c.wrong += 1;
            c.far = c.far.max(h.distance);
        }
    }
    c
}

/// No point farther from the surface than the gap is on the wrong side, and hardly any is without one.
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
        assert!(sum.open * 200 <= sum.points && sum.near * 200 <= sum.points, "{gap}: {sum:?}");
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
