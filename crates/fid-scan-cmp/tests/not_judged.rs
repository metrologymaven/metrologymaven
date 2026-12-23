//! SCAN.CMP.DEV.PRIM: a point whose closest point is not found takes no other point with it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../../fid-geo-cad/tests/common/solids.rs"]
mod solids;

#[path = "../../fid-geo-dist/tests/common/prism.rs"]
mod prism;

use core::sync::atomic::AtomicBool;

use fid_geo_cad::{
    Body, BodyBuilder, Curve2, CurveDef, CurveParams, EntityIx, FaceIx, Frame, Sense, SurfaceDef, SurfaceParams,
};
use fid_geo_dist::{BatchConfig, FaceSetTarget, Unanswered};
use fid_geo_types::{FrameRef, PointSet};
use fid_kci::AlgorithmId;
use fid_scan_cmp::{
    deviation, deviation_field, DevError, DevParams, DevResult, DevStatus, DeviationField, FieldError, FieldProvenance,
    Method, NoMatchReason, NominalRef,
};
use fid_types::Digest;
use solids::{metres, Shape, IDENTITY};

/// A post with a domed B-spline end, `z = 18 - 0.03 r^2` mm.
const POST: Shape = Shape::Dome(11.0, 18.0, 0.03, 16.0);

const FRAME: FrameRef = FrameRef::from_bytes([7; 16]);

/// On the axis below the dome a whole circle of it is equally near, 8.8 mm from the axis.
const LOST: [f64; 3] = [0.0, 0.0, -1.0];

const WHY: Unanswered = Unanswered::Search;

/// The field of `points` against `set`, by the shortest distance.
fn field(set: &FaceSetTarget<'_>, points: &[[f64; 3]]) -> Result<DeviationField, DevError> {
    field_with(set, points, &BatchConfig::default())
}

fn field_with(set: &FaceSetTarget<'_>, points: &[[f64; 3]], config: &BatchConfig) -> Result<DeviationField, DevError> {
    let nominal = NominalRef::Cad(set);
    let points = PointSet::from_points(FRAME, points).unwrap();
    let d = |b: u8| Digest::from_bytes([b; 32]);
    let provenance = FieldProvenance {
        method: Method::Shortest,
        max_distance_m: 1.0,
        max_angle_rad: 3.0,
        alignment_id: "aln-1".to_string(),
        alignment_digest: d(1),
        actual_digest: d(2),
        nominal_digest: d(3),
        nominal_kind: nominal.kind(),
        actual_selection: None,
        nominal_selection: None,
        algorithm_id: AlgorithmId::parse(Method::Shortest.algorithm()).unwrap(),
        kernel_version: "0.0.1".to_string(),
    };
    deviation_field(&points, nominal, provenance, config, &AtomicBool::new(false))
}

fn face(body: &Body, k: usize) -> FaceIx {
    match body.lookup(body.faces()[k].id()) {
        Some(EntityIx::Face(f)) => f,
        x => panic!("{x:?}"),
    }
}

/// Side of the squares, metres.
const L: f64 = 0.1;

/// Two squares that meet at a right angle: `z = 0` and `x = L`. The second one's surface is `gap` farther
/// out than its edges, which have their places on it given as an imported body has them.
fn corner(gap: f64) -> Body {
    let mut b = BodyBuilder::new([9; 16]);
    for p in [[0., 0., 0.], [L, 0., 0.], [L, L, 0.], [0., L, 0.], [L, 0., -L], [L, L, -L]] {
        b.add_vertex(p, None);
    }
    let (x, y, down) = ([1., 0., 0.], [0., 1., 0.], [0., 0., -1.]);
    for (from, to, at, dir, side) in [
        (0, 1, [0., 0., 0.], x, y),
        (1, 2, [L, 0., 0.], y, x),
        (3, 2, [0., L, 0.], x, y),
        (0, 3, [0., 0., 0.], y, x),
        (1, 4, [L, 0., 0.], down, x),
        (4, 5, [L, 0., -L], y, x),
        (2, 5, [L, L, 0.], down, x),
    ] {
        let frame = Frame { origin: at, axis: side, ref_dir: dir };
        let line = CurveDef::analytic(CurveParams::Line { frame }).unwrap();
        b.add_edge(Some(line), from, to, [0.0, L], None);
    }
    for (edge, sense, at, dir) in [
        (0, Sense::Same, [0., 0.], [1., 0.]),
        (1, Sense::Same, [L, 0.], [0., 1.]),
        (2, Sense::Reversed, [0., L], [1., 0.]),
        (3, Sense::Reversed, [0., 0.], [0., 1.]),
        (5, Sense::Same, [0., -L], [1., 0.]),
        (6, Sense::Reversed, [L, 0.], [0., -1.]),
        (1, Sense::Reversed, [0., 0.], [1., 0.]),
        (4, Sense::Same, [0., 0.], [0., -1.]),
    ] {
        b.add_coedge(edge, sense, Some(Curve2::line(at, dir).unwrap()), None);
    }
    let up = Frame { origin: [0.; 3], axis: [0., 0., 1.], ref_dir: x };
    let out = Frame { origin: [L + gap, 0., 0.], axis: x, ref_dir: y };
    for (frame, first) in [(up, 0), (out, 4)] {
        let l = b.add_loop((first..first + 4).collect(), true, None);
        b.add_face(SurfaceDef::analytic(SurfaceParams::Plane { frame }).unwrap(), Sense::Same, vec![l], None);
    }
    b.add_shell(vec![0, 1], false);
    b.build().unwrap()
}

/// A deviation measured to an edge that lies off one of its faces is told with that distance; where it is
/// too large for the part there is no deviation.
#[test]
fn edges_off_their_faces_are_told() {
    // Beside the shared edge, and over the middle of the first square.
    let points = [[L + 1e-3, L / 2.0, 1e-3], [L / 2.0, L / 2.0, 1e-3]];
    for gap in [0.0, 3e-6, 12e-6, 40e-6] {
        let body = corner(gap);
        let set = FaceSetTarget::new(&body, FRAME, &[face(&body, 0), face(&body, 1)]).unwrap();
        let limit = set.incidence().gap_limit_m();
        assert!((limit - 1e-4 * 3f64.sqrt() * L).abs() < 1e-12, "{limit:e}");
        let f = field(&set, &points).unwrap();
        assert!((f.value(1).unwrap() - 1e-3).abs() < 1e-12);
        if gap > limit {
            assert_eq!((f.value(0), f.not_judged()), (None, &[(0, Unanswered::EdgeOffFace)][..]));
            assert!(f.at_loose_edges().is_empty());
            continue;
        }
        assert!((f.value(0).unwrap() - 2f64.sqrt() * 1e-3).abs() <= gap + 1e-12, "{gap}: {:?}", f.value(0));
        assert!(f.not_judged().is_empty());
        match f.at_loose_edges() {
            [] => assert_eq!(gap, 0.0),
            [(0, off)] => assert!((off - gap).abs() < 1e-12, "{gap}: {off:e}"),
            x => panic!("{gap}: {x:?}"),
        }
    }
}

/// Points over a face that lies inside its edges at a sharp tip: the edge is nearest, the side is that of the face.
#[test]
fn points_beside_a_sharp_edge_keep_their_side() {
    let part = |gap: f64| prism::Part { off: vec![0.0, -gap, 0.0], ..prism::tip(10.0, [prism::Side::Flat; 2]) };
    let points = [[0.2107729146768017e-3, -2.2180040055347265e-3, 51.99961933307833e-3], [0.05, -1e-3, 0.03]];
    for gap in [0.0, 1e-6, 1e-5, 3e-5] {
        let body = part(gap).body();
        let faces: Vec<FaceIx> = (0..body.faces().len()).map(|k| face(&body, k)).collect();
        let f = field(&FaceSetTarget::new(&body, FRAME, &faces).unwrap(), &points).unwrap();
        for (k, p) in points.iter().enumerate() {
            let v = f.value(k).unwrap();
            assert!((v + p[1]).abs() <= 1.1 * gap + 1e-9, "{gap}: {v} at {p:?}");
        }
    }
}

#[test]
fn a_lost_point_is_named_and_the_others_are_compared() {
    let body = POST.body(IDENTITY).unwrap().body;
    let dome = body.faces().iter().find(|f| f.surface().as_nurbs().is_some()).unwrap();
    let Some(EntityIx::Face(dome)) = body.lookup(dome.id()) else { panic!() };
    let set = FaceSetTarget::new(&body, FRAME, &[dome]).unwrap();
    let nominal = NominalRef::Cad(&set);
    let lost = metres(LOST);
    let params = DevParams { method: Method::Shortest, max_distance: 1.0, max_angle: 3.0 };
    assert_eq!(deviation(lost, None, nominal, &params), Ok(DevResult::NoMatch(NoMatchReason::NotJudged(WHY))));

    // Above the top, on the axis.
    let mut points = vec![metres([0.0, 0.0, 19.0]); 39];
    points.insert(7, lost);
    let f = field(&set, &points).unwrap();
    assert_eq!((f.not_judged(), f.not_judged_limit()), (&[(7, WHY)][..], 2));
    assert_eq!(f.status(7), Some(DevStatus::NoMatch));
    let stats = f.stats().unwrap();
    assert_eq!((stats.valid, stats.no_match), (39, 1));
    assert!((stats.mean.unwrap() - 1e-3).abs() < 1e-9);
    // Two of 40 are one in 20; two of 39 are more. A single one never refuses.
    points[30] = lost;
    assert_eq!(field(&set, &points).unwrap().not_judged(), [(7, WHY), (30, WHY)]);
    points.pop();
    let refused = DevError::Field(FieldError::NotJudged { count: 2, compared: 39, first: 7, why: WHY });
    assert_eq!(field(&set, &points), Err(refused));
    assert_eq!(field(&set, &[lost]).unwrap().not_judged(), [(0, WHY)]);
}

/// A reference ball: a sphere without any edge, compared from inside and outside, and at its poles.
#[test]
fn a_whole_ball_is_compared() {
    for r in [0.5, 12.7, 150.0] {
        for at in [IDENTITY, solids::SKEW] {
            let body = Shape::Whole(r).body(at).unwrap().body;
            let set = FaceSetTarget::new(&body, FRAME, &[face(&body, 0)]).unwrap();
            let mut points = Vec::new();
            let mut want = Vec::new();
            for dir in [[0., 0., 1.], [0., 0., -1.], [1., 0., 0.], [-1., 0., 0.], [0.6, 0., 0.8], [0.48, -0.64, 0.6]] {
                for off in [-0.3, -1e-3, 0.0, 1e-3, 0.2] {
                    points.push(metres(at.point(solids::sc(dir, r + off * r))));
                    want.push(1e-3 * off * r);
                }
            }
            let f = field(&set, &points).unwrap();
            assert!(f.not_judged().is_empty() && f.at_loose_edges().is_empty());
            for (i, w) in want.iter().enumerate() {
                let got = f.value(i).unwrap();
                assert!((got - w).abs() < 1e-12, "{r}: {:?} {got:e} for {w:e}", points[i]);
            }
        }
    }
}

/// Too many lost points end the comparison long before the last one, at the same place for any number of threads.
#[test]
fn too_many_lost_points_end_the_comparison_early() {
    let body = corner(40e-6);
    let set = FaceSetTarget::new(&body, FRAME, &[face(&body, 0), face(&body, 1)]).unwrap();
    // Every third point is beside the edge that lies too far off its face.
    let at = |i: usize| if i % 3 == 1 { [L + 1e-3, L / 2.0, 1e-3] } else { [L / 2.0, L / 2.0, 1e-3] };
    let points: Vec<[f64; 3]> = (0..20_000).map(at).collect();
    for threads in [1, 2, 5] {
        for block in [64, 1024] {
            // One in 20 is reached in the fourth part of 1,000 points.
            let refused = DevError::Field(FieldError::NotJudged {
                count: 1333,
                compared: 20_000,
                first: 1,
                why: Unanswered::EdgeOffFace,
            });
            assert_eq!(field_with(&set, &points, &BatchConfig { threads, block }), Err(refused));
        }
    }
}
