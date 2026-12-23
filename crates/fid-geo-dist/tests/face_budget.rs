//! A point whose trim search ends without an answer beside the pole of a spline face costs that point only
//! (GEO.DIST.FACE.BODY). The part is an eighth of a ball of
//! radius R at the origin: its round face is a rational spline that closes to one point at [0, 0, R].

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::f64::consts::FRAC_1_SQRT_2;

use fid_geo_cad::{
    Body, BodyBuilder, Curve2, CurveDef, CurveParams, FaceIx, Frame, Sense, SurfaceDef, SurfaceParams, TrimError,
};
use fid_geo_dist::{BodyError, FaceError, FaceSetTarget, ProjectionOptions, Unanswered};
use fid_geo_nurbs::{NurbsCurve, NurbsCurveParts, NurbsSurface, NurbsSurfaceParts};
use fid_geo_types::FrameRef;

const R: f64 = 2e-3;
const QUARTER: [([f64; 2], f64); 3] = [([1.0, 0.0], 1.0), ([1.0, 1.0], FRAC_1_SQRT_2), ([0.0, 1.0], 1.0)];

fn eighth() -> Body {
    let knots = vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
    let (mut ctrl, mut weights) = (Vec::new(), Vec::new());
    for (along, w) in QUARTER {
        for (up, x) in QUARTER {
            ctrl.push([R * along[0] * up[0], R * along[1] * up[0], R * up[1]]);
            weights.push(w * x);
        }
    }
    let arc = |a: [f64; 3], b: [f64; 3]| {
        let ctrl = QUARTER.map(|(c, _)| std::array::from_fn(|k| R * (c[0] * a[k] + c[1] * b[k]))).to_vec();
        let weights = Some(QUARTER.map(|c| c.1).to_vec());
        let parts = NurbsCurveParts { degree: 2, knots: knots.clone(), ctrl, weights, periodic: false };
        Some(CurveDef::nurbs(NurbsCurve::new(parts).unwrap()).unwrap())
    };
    let (x, y, z) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
    let mut b = BodyBuilder::new([4; 16]);
    let corner = [x, y, z].map(|c| b.add_vertex(c.map(|v| R * v), None));
    let centre = b.add_vertex([0.0; 3], None);
    let equator = b.add_edge(arc(x, y), corner[0], corner[1], [0.0, 1.0], None);
    let up_y = b.add_edge(arc(y, z), corner[1], corner[2], [0.0, 1.0], None);
    let up_x = b.add_edge(arc(x, z), corner[0], corner[2], [0.0, 1.0], None);
    let spoke = [(x, y), (y, z), (z, x)].into_iter().zip(corner).map(|((ref_dir, axis), end)| {
        let frame = Frame { origin: [0.0; 3], axis, ref_dir };
        (CurveDef::analytic(CurveParams::Line { frame }).unwrap(), end)
    });
    let spoke: Vec<usize> = spoke.map(|(c, end)| b.add_edge(Some(c), centre, end, [0.0, R], None)).collect();

    let line = |o: [f64; 2], d: [f64; 2]| Some(Curve2::line(o, d).unwrap());
    let ball = vec![
        b.add_coedge(equator, Sense::Same, line([0.0, 0.0], [1.0, 0.0]), None),
        b.add_coedge(up_y, Sense::Same, line([1.0, 0.0], [0.0, 1.0]), None),
        b.add_coedge(up_x, Sense::Reversed, line([0.0, 0.0], [0.0, 1.0]), None),
    ];
    let parts = NurbsSurfaceParts {
        degree_u: 2,
        degree_v: 2,
        knots_u: knots.clone(),
        knots_v: knots.clone(),
        n_u: 3,
        n_v: 3,
        ctrl,
        weights: Some(weights),
        periodic_u: false,
        periodic_v: false,
    };
    let lp = b.add_loop(ball, true, None);
    let mut faces =
        vec![b.add_face(SurfaceDef::nurbs(NurbsSurface::new(parts).unwrap()).unwrap(), Sense::Same, vec![lp], None)];
    for (axis, ref_dir, walk) in [
        (z, x, [(spoke[1], Sense::Same), (equator, Sense::Reversed), (spoke[0], Sense::Reversed)]),
        (x, y, [(spoke[2], Sense::Same), (up_y, Sense::Reversed), (spoke[1], Sense::Reversed)]),
        (y, z, [(spoke[0], Sense::Same), (up_x, Sense::Same), (spoke[2], Sense::Reversed)]),
    ] {
        let frame = Frame { origin: [0.0; 3], axis: axis.map(|v| -v), ref_dir };
        let members = walk.map(|(e, s)| b.add_coedge(e, s, None, None)).to_vec();
        let lp = b.add_loop(members, true, None);
        let plane = SurfaceDef::analytic(SurfaceParams::Plane { frame }).unwrap();
        faces.push(b.add_face(plane, Sense::Same, vec![lp], None));
    }
    b.add_shell(faces, true);
    b.build().unwrap()
}

#[test]
fn a_point_beside_a_pole_costs_only_itself() {
    let body = eighth();
    let all: Vec<FaceIx> = body.shells().iter().flat_map(|s| s.faces().to_vec()).collect();
    let set = FaceSetTarget::new(&body, FrameRef::from_bytes([7; 16]), &all).unwrap();
    let mut state = 0x5eed_u64;
    let mut rng = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        2.0 * (state >> 11) as f64 / (1u64 << 53) as f64 - 1.0
    };
    let (mut budget, mut points) = (0, 0);
    for reach in [1e-9, 1e-8, 3e-8, 1e-7, 1e-6] {
        for _ in 0..60 {
            let p = [reach * rng(), reach * rng(), R + reach * rng()];
            points += 1;
            match set.closest(p, &ProjectionOptions::default()) {
                Ok(hit) => {
                    let (_, hit) = hit.unwrap();
                    // The part is convex, and near its tip it is the corner of three half spaces, but for the curve.
                    let exact = [p[0].min(0.0), p[1].min(0.0), (p[2] - R).max(0.0)].map(|d| d * d).iter().sum::<f64>();
                    let outside = p[0] < 0.0 || p[1] < 0.0 || p[2] > R;
                    assert!(!outside || (hit.distance - exact.sqrt()).abs() < 2e-9, "{p:?}: {hit:?}");
                }
                Err(e) => {
                    assert_eq!(e.of_the_point(), Some(Unanswered::Search), "{p:?}: {e:?}");
                    let trim = |e: &FaceError| matches!(e, FaceError::Trim(TrimError::Budget));
                    budget += usize::from(matches!(&e, BodyError::Face { error, .. } if trim(error)));
                }
            }
        }
    }
    assert!(budget > 0 && points == 300, "{budget} of {points}");
}
