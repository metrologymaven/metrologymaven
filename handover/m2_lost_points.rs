//! M2: a best fit to a CAD face leaves out points without an answer and does not say so.
//! Goes to `crates/fid-align-solve/tests/`. Run with `--nocapture` for the numbers.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../../fid-geo-cad/tests/common/solids.rs"]
mod solids;

use core::sync::atomic::AtomicBool;

use fid_align_solve::{
    bestfit, validate, BestfitParams, CadReference, DofLocks, FrameContext, LockFrameRef, Metric, Reference, Scope,
    StopCriteria, Threshold, WeightSpec,
};
use fid_geo_cad::EntityIx;
use fid_geo_dist::FaceSetTarget;
use fid_geo_frame::{FrameId, FrameTree, Rigid};
use fid_geo_types::{FrameRef, PointSet};
use solids::{metres, Shape, IDENTITY};

/// 380 points on the dome `z = 18 - 0.03 r^2` mm and 20 at `(beside, 0, -1)` mm.
fn measured(beside: f64) -> Vec<[f64; 3]> {
    let mut out: Vec<[f64; 3]> = (0..380)
        .map(|i| {
            let r = 10.5 * ((f64::from(i) + 0.5) / 380.0).sqrt();
            let a = f64::from(i) * 2.399_963_229_728_653;
            metres([r * a.cos(), r * a.sin(), 18.0 - 0.03 * r * r])
        })
        .collect();
    out.extend([metres([beside, 0.0, -1.0]); 20]);
    out
}

/// Shift in mm, turn in degrees, points left out, and what the result says; or the refusal.
fn fit(beside: f64) -> Result<(f64, f64, u64, String), String> {
    let frame = FrameRef::from_bytes([7; 16]);
    let body = Shape::Dome(11.0, 18.0, 0.03, 16.0).body(IDENTITY).unwrap().body;
    let dome = body.faces().iter().find(|f| f.surface().as_nurbs().is_some()).unwrap();
    let Some(EntityIx::Face(dome)) = body.lookup(dome.id()) else { panic!() };
    let set = FaceSetTarget::new(&body, frame, &[dome]).unwrap();
    let cad = CadReference::new(&set).unwrap();
    let points = measured(beside);
    let tree = FrameTree::new();
    let context = FrameContext { tree: &tree, parent: FrameId::WORLD };
    let weights = WeightSpec { per_point: None, per_region: Vec::new() };
    let constraints =
        validate(DofLocks::NONE, LockFrameRef::Parent, &context, &Rigid::IDENTITY, &weights, points.len()).unwrap();
    let params = BestfitParams {
        frame,
        scope: Scope::GLOBAL,
        metric: Metric::PointToPoint,
        constraints: &constraints,
        outlier: None,
        stop: StopCriteria::default(),
        max_corr_distance: None,
        threads: 1,
        cond_threshold: Threshold::DEFAULT,
    };
    let points = PointSet::from_points(frame, &points).unwrap();
    let out = bestfit(&points, Reference::Cad(&cad), &params, &AtomicBool::new(false)).map_err(|e| e.to_string())?;
    let pose = out.final_pose().or(out.not_converged_pose()).unwrap().pose();
    let shift = pose.t().iter().map(|x| x * x).sum::<f64>().sqrt() * 1e3;
    let trace = pose.r()[0][0] + pose.r()[1][1] + pose.r()[2][2];
    let stats = out.report().stats();
    let said = format!(
        "status {:?}, {}, used {}, rejected {}, warnings {:?}, {:?}",
        out.status(),
        out.verdict().as_str(),
        stats.n_used(),
        stats.n_rejected(),
        out.warnings(),
        out.iterations().last().unwrap().correspondence
    );
    Ok((shift, ((trace - 1.0) / 2.0).clamp(-1.0, 1.0).acos().to_degrees(), stats.n_rejected(), said))
}

#[test]
fn lost_points_can_decide_the_pose() {
    let (on, beside) = (fit(0.0), fit(0.05).unwrap());
    println!("0.05 mm beside the axis: shift {:.4} mm, turn {:.4} deg, left out {}; {}", beside.0, beside.1, beside.2, beside.3);
    assert_eq!(beside.2, 0);
    assert!(beside.0 > 0.1, "{beside:?}");
    let on = match on {
        Ok(on) => on,
        // A refusal says that there are points without an answer.
        Err(e) => return println!("on the axis: refused, {e}"),
    };
    println!("on the axis: shift {:.7} mm, turn {:.7} deg, left out {}; {}", on.0, on.1, on.2, on.3);
    assert_eq!(on.2, 20);
    assert!(on.0 < 1e-6);
    // The pose hangs on 20 points of which nothing is known: status Ok without a word is not enough.
    assert!(on.3.contains("NotJudged"), "no warning tells of the 20 points without an answer: {}", on.3);
}
