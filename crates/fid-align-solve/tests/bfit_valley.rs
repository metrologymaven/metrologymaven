//! ALN.BFIT.STOP AC-9 (D-092): fits whose solution lies in a flat valley, where a short step does not mean
//! that little is left. The answer is known from the symmetry of the points, not from a run.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_align_solve::{
    bestfit, validate, BestfitError, BestfitOutput, BestfitParams, CadReference, Dof, DofLocks, FrameContext,
    LockFrameRef, Metric, Reference, Scope, StopCriteria, Threshold, WeightSpec,
};
use fid_geo_cad::{Body, BodyBuilder, CurveDef, CurveParams, Frame as CadFrame, Sense, SurfaceDef, SurfaceParams};
use fid_geo_dist::BodyTarget;
use fid_geo_frame::{FrameId, FrameTree, Rigid};
use fid_geo_types::{FrameRef, PointSet};
use std::{f64::consts::TAU, sync::atomic::AtomicBool};

type P3 = [f64; 3];
const RADIUS: f64 = 0.01;
const HALF: f64 = 0.03;

/// A cylinder about X.
fn shaft() -> Body {
    let mut b = BodyBuilder::new(*b"aln-bfit-valley1");
    let (axis, up) = ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
    let mut circle = |x: f64| {
        let v = b.add_vertex([x, 0.0, RADIUS], None);
        let frame = CadFrame { origin: [x, 0.0, 0.0], axis, ref_dir: up };
        let c = CurveDef::analytic(CurveParams::Circle { frame, radius: RADIUS }).unwrap();
        (v, b.add_edge(Some(c), v, v, [0.0, TAU], None))
    };
    let ((v0, c0), (v1, c1)) = (circle(-HALF), circle(HALF));
    let frame = CadFrame { origin: [-HALF, 0.0, RADIUS], axis: up, ref_dir: axis };
    let line = CurveDef::analytic(CurveParams::Line { frame }).unwrap();
    let seam = b.add_edge(Some(line), v0, v1, [0.0, 2.0 * HALF], None);
    let frame = CadFrame { origin: [-HALF, 0.0, 0.0], axis, ref_dir: up };
    let s = SurfaceDef::analytic(SurfaceParams::Cylinder { frame, radius: RADIUS }).unwrap();
    use Sense::{Reversed, Same};
    let ring = [(c0, Same), (seam, Same), (c1, Reversed), (seam, Reversed)];
    let ring = ring.map(|(e, s)| b.add_coedge(e, s, None, None)).to_vec();
    let ring = b.add_loop(ring, true, None);
    let face = b.add_face(s, Same, vec![ring], None);
    b.add_shell(vec![face], false);
    b.build().unwrap()
}

/// Points over the angle `arc` to both sides of the top, scanned `off` too far out. The height is locked, so the
/// fit cannot take that up; sideways only the curvature holds the part. By symmetry the start error is the answer.
fn fit(metric: Metric, arc: f64, off: f64, start: &Rigid, limit: u64) -> Result<BestfitOutput, BestfitError> {
    let frame = FrameRef::from_bytes([1; 16]);
    let body = shaft();
    let target = BodyTarget::new(&body, frame).unwrap();
    let cad = CadReference::new(target.set()).unwrap();
    let mut points: Vec<P3> = Vec::new();
    for i in -5..=5 {
        for j in -10..=10 {
            let (s, c) = (arc * f64::from(j) / 10.0).sin_cos();
            points.push([0.8 * HALF * f64::from(i) / 5.0, (RADIUS + off) * s, (RADIUS + off) * c]);
        }
    }
    let locks = [Dof::Tx, Dof::Tz, Dof::Rx].iter().fold(0u8, |b, d| b | 1 << *d as u8);
    let tree = FrameTree::new();
    let ctx = FrameContext { tree: &tree, parent: FrameId::WORLD };
    let locks = DofLocks::from_bits(locks).unwrap();
    let cs = validate(locks, LockFrameRef::Parent, &ctx, start, &WeightSpec::default(), points.len()).unwrap();
    let params = BestfitParams {
        frame,
        scope: Scope::GLOBAL,
        metric,
        constraints: &cs,
        outlier: None,
        stop: StopCriteria { max_iterations: limit, ..StopCriteria::default() },
        max_corr_distance: None,
        threads: 1,
        cond_threshold: Threshold::DEFAULT,
    };
    bestfit(&PointSet::from_points(frame, &points).unwrap(), Reference::Cad(&cad), &params, &AtomicBool::new(false))
}

/// How sideways the part is, and what it was estimated to be.
#[test]
fn a_flat_valley_is_never_ok_too_early() {
    let shifted = |y: f64| Rigid::new([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [0.0, y, 0.0]).unwrap();
    let (mut ok, mut open, mut tipped) = (0, 0, 0);
    for metric in [Metric::PointToPlane, Metric::PointToPoint] {
        for arc in [0.5, 0.2, 0.1, 0.05, 0.02] {
            for off in [0.0, 1e-5, 2e-5, 5e-5, -1e-5, -2e-5, -5e-5] {
                for side in [1e-4, 1e-8] {
                    let what = format!("{metric:?}, arc {arc}, off {off:e}, start {side:e}");
                    let out = fit(metric, arc, off, &shifted(side), 100).unwrap();
                    let Some(pose) = out.final_pose() else {
                        assert!(out.advice().is_some(), "{what}");
                        open += 1;
                        continue;
                    };
                    let y = pose.pose().t()[1].abs();
                    let objective = |o: &BestfitOutput| o.iterations().last().unwrap().objective;
                    if y > 1e-6 {
                        // Scanned too small on a narrow arc, the middle is no minimum: the part tips to one side,
                        // and both sides are as good. The fit found one of them, which nothing tells.
                        let middle = fit(metric, arc, off, &shifted(0.0), 1).unwrap();
                        assert!(off < 0.0 && objective(&out) < objective(&middle), "{what}: {y:e}");
                        tipped += 1;
                        continue;
                    }
                    assert!(y <= out.rest().unwrap().translation && y <= 1e-9, "{what}: {y:e} of {:?}", out.rest());
                    ok += 1;
                }
            }
        }
    }
    // Every kind of end happens.
    assert!(ok > 60 && open > 20 && tipped > 10, "{ok} {open} {tipped}");
}
