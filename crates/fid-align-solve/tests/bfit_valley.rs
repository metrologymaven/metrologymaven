//! ALN.BFIT.STOP AC-9 (D-092): fits whose solution lies in a flat valley, where a short step does not mean
//! that little is left. The answer is known from the symmetry of the points, not from a run.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_align_solve::stop::{Stopped, Verdict};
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

/// A cylinder about X, with an end face at its far end.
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
    let frame = CadFrame { origin: [HALF, 0.0, 0.0], axis, ref_dir: up };
    let edge = b.add_coedge(c1, Same, None, None);
    let ring = b.add_loop(vec![edge], true, None);
    let end = b.add_face(SurfaceDef::analytic(SurfaceParams::Plane { frame }).unwrap(), Same, vec![ring], None);
    b.add_shell(vec![face, end], false);
    b.build().unwrap()
}

/// Points over the angle `arc` to both sides of the top, scanned `off` too far out. The height is locked, so the
/// fit cannot take that up; sideways only the curvature holds the part. By symmetry the start error is the answer.
fn fit(metric: Metric, arc: f64, off: f64, start: &Rigid, limit: u64) -> Result<BestfitOutput, BestfitError> {
    solve(metric, arc, off, start, limit, false)
}

/// With `face` there are points on the end face too, and the length is free.
fn solve(
    metric: Metric,
    arc: f64,
    off: f64,
    start: &Rigid,
    limit: u64,
    face: bool,
) -> Result<BestfitOutput, BestfitError> {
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
    let mut locks = vec![Dof::Tz, Dof::Rx];
    if face {
        points.extend((0..12).map(|k| (TAU * f64::from(k) / 12.0).sin_cos()).map(|(s, c)| [HALF, 7e-3 * c, 7e-3 * s]));
    } else {
        locks.push(Dof::Tx);
    }
    let locks = locks.iter().fold(0u8, |b, d| b | 1 << *d as u8);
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
    flat_valley_is_never_ok_too_early(Metric::PointToPlane);
}

#[test]
fn a_flat_valley_is_never_ok_too_early_with_distances() {
    flat_valley_is_never_ok_too_early(Metric::PointToPoint);
}

fn flat_valley_is_never_ok_too_early(metric: Metric) {
    let shifted = |y: f64| Rigid::new([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [0.0, y, 0.0]).unwrap();
    let (mut ok, mut open, mut tipped) = (0, 0, 0);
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
                assert!(y <= out.rest().unwrap().translation + 1e-13 && y <= 1e-9, "{what}: {y:e} of {:?}", out.rest());
                ok += 1;
            }
        }
    }
    // Every kind of end happens.
    assert!(ok > 50 && open > 10 && tipped > 0, "{ok} {open} {tipped}");
}

/// Scanned too small on a narrow arc, a part tips to one side and seems to rest there, but it could twist on from
/// there: it lies on a saddle. This was `ok` before the curvature counted.
#[test]
fn a_saddle_is_no_end() {
    let shifted = Rigid::new([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [0.0, 1e-4, 0.0]).unwrap();
    for metric in [Metric::PointToPlane, Metric::PointToPoint] {
        let out = fit(metric, 0.05, -5e-5, &shifted, 100).unwrap();
        assert_eq!(out.verdict(), Verdict::Stopped(Stopped::Stalled));
        assert!(out.advice().unwrap().starts_with("nothing holds the part"));
        // To a caller that takes a place with an open direction it is none.
        assert!(!out.rests_where_open());
        let rests = out.iterations().last().unwrap().objective;
        let t = out.not_converged_pose().unwrap().pose().t();
        let (s, c) = 1e-3f64.sin_cos();
        let twisted = Rigid::new([[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]], t).unwrap();
        let on = fit(metric, 0.05, -5e-5, &twisted, 600).unwrap();
        assert!(on.iterations().last().unwrap().objective < rests - 1e-13, "{metric:?}");
    }
}

/// A fast part of the motion hides the slow one: the length and the tilt settle in two steps, while sideways a step
/// makes 1 to 10 % of the way. The first version ended here with 9e-9 m left and stated 6e-10 m. By symmetry the
/// part belongs in the middle.
#[test]
fn a_fast_part_does_not_hide_the_slow_one() {
    fast_part_does_not_hide_the_slow_one(Metric::PointToPlane);
}

#[test]
fn a_fast_part_does_not_hide_the_slow_one_with_distances() {
    fast_part_does_not_hide_the_slow_one(Metric::PointToPoint);
}

fn fast_part_does_not_hide_the_slow_one(metric: Metric) {
    let mut ok = 0;
    for (arc, part) in [(0.1f64, 0.9), (0.1, 0.97), (0.2, 0.95), (0.3, 0.9), (0.2, 0.5)] {
        // At this size the middle would be no minimum any more.
        let flat = (-10..=10).map(|j| (arc * f64::from(j) / 10.0).sin().powi(2)).sum::<f64>() / 21.0;
        for tilt in [1e-4f64, 1e-3, 1e-2] {
            for (along, side) in [(0.0, 3e-9), (1e-4, 1e-8), (1e-3, 3e-9), (1e-3, 5e-8)] {
                let (s, c) = tilt.sin_cos();
                let turn = [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]];
                let start = Rigid::new(turn, [along, side, 0.0]).unwrap();
                let out = solve(metric, arc, -RADIUS * flat * part, &start, 100, true).unwrap();
                let Some(pose) = out.final_pose() else { continue };
                let (y, rest) = (pose.pose().t()[1].abs(), out.rest().unwrap());
                let what = format!("{metric:?}, arc {arc}, part {part}, tilt {tilt}, start {along:e} {side:e}");
                // 1e-13 m for the rounding of the points, which weighs more where little holds the part.
                assert!(y <= 1e-9 && y <= rest.translation + 1e-13, "{what}: {y:e} of {rest:?}");
                ok += 1;
            }
        }
    }
    assert_eq!(ok, 60);
}

/// Two sections of the shaft, each with its own arc and size, so that each finds its middle at its own rate. The fast
/// one hides the slow one: such runs ended with up to 1e-8 m left and stated 5e-10 m.
#[test]
fn two_sections_with_their_own_rates_come_to_the_middle() {
    let frame = FrameRef::from_bytes([1; 16]);
    let body = shaft();
    let target = BodyTarget::new(&body, frame).unwrap();
    let cad = CadReference::new(target.set()).unwrap();
    let flat = |arc: f64| (-10..=10).map(|j| (arc * f64::from(j) / 10.0).sin().powi(2)).sum::<f64>() / 21.0;
    let tree = FrameTree::new();
    let ctx = FrameContext { tree: &tree, parent: FrameId::WORLD };
    let locks = [Dof::Tx, Dof::Tz, Dof::Rx, Dof::Ry].iter().fold(0u8, |b, d| b | 1 << *d as u8);
    let locks = DofLocks::from_bits(locks).unwrap();
    for (fast, slow) in [(0.3, 0.9), (0.5, 0.98), (0.8, 0.99), (0.8, 0.999)] {
        // By how much each section is too small, as a part of the size at which the middle is no minimum any more.
        let sections = [(-0.02, 0.3, fast), (0.02, 0.2, slow)];
        let points = sections.iter().flat_map(|&(x, arc, part)| {
            let r = RADIUS * (1.0 - flat(arc) * part);
            (-10..=10).map(move |j| (arc * f64::from(j) / 10.0).sin_cos()).map(move |(s, c)| [x, r * s, r * c])
        });
        let points = PointSet::from_points(frame, &points.collect::<Vec<P3>>()).unwrap();
        for (y0, y1) in [(1e-7, 1e-8), (1e-5, 3e-9), (1.7e-5, 3e-8), (1e-4, -3e-9), (1e-4, 1e-7)] {
            let (s, c) = ((y1 - y0) / 0.04f64).atan().sin_cos();
            let start = Rigid::new([[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]], [0.0, (y0 + y1) / 2.0, 0.0]).unwrap();
            let cs = validate(locks, LockFrameRef::Parent, &ctx, &start, &WeightSpec::default(), 42).unwrap();
            for metric in [Metric::PointToPlane, Metric::PointToPoint] {
                for tol in [1e-9, 1e-7] {
                    let params = BestfitParams {
                        frame,
                        scope: Scope::GLOBAL,
                        metric,
                        constraints: &cs,
                        outlier: None,
                        stop: StopCriteria { translation_tol: tol, rotation_tol: tol, ..StopCriteria::default() },
                        max_corr_distance: None,
                        threads: 1,
                        cond_threshold: Threshold::DEFAULT,
                    };
                    let what = format!("{metric:?} {fast} {slow} from {y0:e} {y1:e}, tol {tol:e}");
                    let out = bestfit(&points, Reference::Cad(&cad), &params, &AtomicBool::new(false)).unwrap();
                    let pose = out.final_pose().unwrap_or_else(|| panic!("{what}: {}", out.verdict())).pose();
                    let y = [-0.02, 0.02].map(|x| (pose.t()[1] + x * pose.r()[1][0]).abs());
                    let rest = out.rest().unwrap().translation;
                    assert!(y.iter().all(|y| *y <= tol && *y <= rest + 1e-13), "{what}: {y:?} of {rest:e}");
                }
            }
        }
    }
}

/// Every point counts in the curvature, not a sample: 9,000 points in no order, two passes with a point of each in
/// turn of which one is off, and one point that weighs more than all others. The middle is the answer by symmetry.
#[test]
fn many_points_are_held_by_all_of_them() {
    let frame = FrameRef::from_bytes([1; 16]);
    let body = shaft();
    let target = BodyTarget::new(&body, frame).unwrap();
    let cad = CadReference::new(target.set()).unwrap();
    let rows = 220;
    let place = |k: usize, r: f64, arc: f64| {
        let (s, c) = (arc * ((k % 41) as f64 - 20.0) / 20.0).sin_cos();
        [-0.024 + 0.048 * (k / 41) as f64 / rows as f64, r * s, r * c]
    };
    let n = 41 * rows;
    // 7919 and the number of points have no common factor.
    let mixed = (0..n).map(|k| place(k * 7919 % n, RADIUS + 1e-5, 0.1)).collect::<Vec<P3>>();
    let passes = (0..n).flat_map(|k| [place(k, RADIUS, 0.1), place(k, RADIUS - 6e-5, 0.1)]).collect::<Vec<P3>>();
    let mut heavy = (0..n).map(|k| place(k, RADIUS + 5e-5, 0.05)).collect::<Vec<P3>>();
    let top = 41 * 110 + 20;
    heavy[top] = [0.0, 0.0, RADIUS];
    let weights = (0..n).map(|k| if k == top { 1e6 } else { 1.0 }).collect::<Vec<f64>>();
    let locks = Dof::ALL.iter().filter(|d| **d != Dof::Ty).fold(0u8, |b, d| b | 1 << *d as u8);
    let locks = DofLocks::from_bits(locks).unwrap();
    let tree = FrameTree::new();
    let ctx = FrameContext { tree: &tree, parent: FrameId::WORLD };
    let start = Rigid::new([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [0.0, 3e-7, 0.0]).unwrap();
    for (what, points, weights) in
        [("mixed", &mixed, None), ("passes", &passes, None), ("heavy", &heavy, Some(weights))]
    {
        let weights = WeightSpec { per_point: weights, ..WeightSpec::default() };
        let cs = validate(locks, LockFrameRef::Parent, &ctx, &start, &weights, points.len()).unwrap();
        for metric in [Metric::PointToPlane, Metric::PointToPoint] {
            let params = BestfitParams {
                frame,
                scope: Scope::GLOBAL,
                metric,
                constraints: &cs,
                outlier: None,
                stop: StopCriteria::default(),
                max_corr_distance: None,
                threads: 2,
                cond_threshold: Threshold::DEFAULT,
            };
            let points = PointSet::from_points(frame, points).unwrap();
            let out = bestfit(&points, Reference::Cad(&cad), &params, &AtomicBool::new(false)).unwrap();
            let pose = out.final_pose().unwrap_or_else(|| panic!("{what} {metric:?}: {}", out.verdict())).pose();
            let (y, rest) = (pose.t()[1].abs(), out.rest().unwrap().translation);
            assert!(y <= 1e-9 && y <= rest + 1e-13, "{what} {metric:?}: {y:e} of {rest:e}");
        }
    }
}

/// Points on the rim of a body, where the cylinder and its end face meet, with noise to all sides. At the end the
/// vectors to the feet hold each other, by a distance that is calculated here.
#[test]
fn points_on_the_rim_of_a_shaft_converge() {
    let frame = FrameRef::from_bytes([1; 16]);
    let body = shaft();
    let target = BodyTarget::new(&body, frame).unwrap();
    let cad = CadReference::new(target.set()).unwrap();
    let foot = |[x, y, z]: P3| {
        let r = y.hypot(z);
        let (side, end) = ([x.min(HALF), y * RADIUS / r, z * RADIUS / r], [HALF, y, z]);
        let far = |q: P3| (0..3).map(|k| (q[k] - [x, y, z][k]).powi(2)).sum::<f64>();
        if r <= RADIUS && far(end) < far(side) {
            end
        } else {
            side
        }
    };
    let locks = DofLocks::from_bits(1 << Dof::Rx as u8).unwrap();
    let tree = FrameTree::new();
    let ctx = FrameContext { tree: &tree, parent: FrameId::WORLD };
    for noise in [1e-6, 1e-4] {
        for seed in 0..10u32 {
            let mut state = u64::from(seed) + 3;
            let mut side = || {
                state = state.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(0x1405_7B7E_F767_814F);
                (state >> 33) as f64 / f64::from(1u32 << 30) - 1.0
            };
            let mut points: Vec<P3> = Vec::new();
            for k in 0..24 {
                let (s, c) = (TAU * f64::from(k) / 24.0).sin_cos();
                for x in [HALF, HALF, 0.0, -0.02] {
                    points.push([x, RADIUS * s, RADIUS * c].map(|v| v + noise * side()));
                }
            }
            let (s, c) = 2e-3f64.sin_cos();
            let start = Rigid::new([[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]], [3e-4, -2e-4, 1e-4]).unwrap();
            let cs = validate(locks, LockFrameRef::Parent, &ctx, &start, &WeightSpec::default(), points.len()).unwrap();
            for metric in [Metric::PointToPlane, Metric::PointToPoint] {
                let params = BestfitParams {
                    frame,
                    scope: Scope::GLOBAL,
                    metric,
                    constraints: &cs,
                    outlier: None,
                    stop: StopCriteria::default(),
                    max_corr_distance: None,
                    threads: 1,
                    cond_threshold: Threshold::DEFAULT,
                };
                let set = PointSet::from_points(frame, &points).unwrap();
                let out = bestfit(&set, Reference::Cad(&cad), &params, &AtomicBool::new(false)).unwrap();
                let what = format!("{metric:?} {noise:e} {seed}");
                let pose = out.final_pose().unwrap_or_else(|| panic!("{what}: {}", out.verdict())).pose();
                let mut pull = [0.0f64; 5];
                for p in &points {
                    let y: P3 =
                        std::array::from_fn(|i| (0..3).map(|k| pose.r()[i][k] * p[k]).sum::<f64>() + pose.t()[i]);
                    let q = foot(y);
                    let v: P3 = std::array::from_fn(|k| y[k] - q[k]);
                    let turns = [y[2] * v[0] - y[0] * v[2], y[0] * v[1] - y[1] * v[0]];
                    for (sum, x) in pull.iter_mut().zip(v.into_iter().chain(turns)) {
                        *sum += x;
                    }
                }
                assert!(pull.iter().all(|x| x.abs() <= 1e-9), "{what}: {pull:?}");
            }
        }
    }
}
