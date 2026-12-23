//! ALN.BFIT.STOP AC-8 and AC-11 (D-092): point to point where edges hold the feet of the points. The answers come
//! from this file: the nearest point by going over all triangles, and Newton's method with difference quotients on
//! the sum of the squared distances. Nothing here is taken from the solver.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_align_solve::{
    bestfit, validate, BestfitError, BestfitOutput, BestfitParams, CadReference, DofLocks, FrameContext, LockFrameRef,
    Metric, Reference, Scope, StopCriteria, Threshold, WeightSpec,
};
use fid_geo_cad::{
    Body, BodyBuilder, Curve2, CurveDef, CurveParams, Frame as CadFrame, Sense, SurfaceDef, SurfaceParams,
};
use fid_geo_dist::{BodyTarget, MeshTarget, SignTarget};
use fid_geo_frame::{FrameId, FrameTree, Rigid};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{FrameRef, Mesh, PointSet};
use std::{array::from_fn, sync::atomic::AtomicBool};

type P3 = [f64; 3];
type M3 = [[f64; 3]; 3];
type Pose = (M3, P3);

fn dot(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn off(p: P3, d: P3, s: f64) -> P3 {
    from_fn(|i| p[i] + s * d[i])
}
fn sub(a: P3, b: P3) -> P3 {
    off(a, b, -1.0)
}
fn cross(a: P3, b: P3) -> P3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn len(a: P3) -> f64 {
    dot(a, a).sqrt()
}
fn put(x: &Pose, p: P3) -> P3 {
    from_fn(|i| dot(x.0[i], p) + x.1[i])
}
fn times(a: &M3, b: &M3) -> M3 {
    from_fn(|i| from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}
/// The turn by the rotation vector `w`.
fn turn(w: P3) -> M3 {
    let angle = len(w);
    let k = if angle > 0.0 { (angle / 2.0).sin() / angle } else { 0.5 };
    let ([x, y, z], q) = (w.map(|c| c * k), (angle / 2.0).cos());
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - q * z), 2.0 * (x * z + q * y)],
        [2.0 * (x * y + q * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - q * x)],
        [2.0 * (x * z - q * y), 2.0 * (y * z + q * x), 1.0 - 2.0 * (x * x + y * y)],
    ]
}
fn inverse(x: &Pose) -> Pose {
    let r: M3 = from_fn(|i| from_fn(|j| x.0[j][i]));
    (r, from_fn(|i| -dot(r[i], x.1)))
}

/// Numbers in [0, 1) that depend on the seed only.
struct Dice(u64);
impl Dice {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
    fn side(&mut self) -> f64 {
        2.0 * self.next() - 1.0
    }
    /// A start error of up to `a` radians and `t` metres.
    fn pose(&mut self, a: f64, t: f64) -> Pose {
        let w = from_fn(|_| a * self.side());
        (turn(w), from_fn(|_| t * self.side()))
    }
}

struct Shape {
    points: Vec<P3>,
    faces: Vec<[u64; 3]>,
}

/// The nearest point of a triangle, by the regions of its corners, edges and inside.
fn nearest(p: P3, [a, b, c]: [P3; 3]) -> P3 {
    let (ab, ac) = (sub(b, a), sub(c, a));
    let on = |from: P3, to: P3| {
        let d = sub(to, from);
        off(from, d, (dot(sub(p, from), d) / dot(d, d)).clamp(0.0, 1.0))
    };
    let n = cross(ab, ac);
    let foot = off(p, n, -dot(sub(p, a), n) / dot(n, n));
    let inside = [(a, b), (b, c), (c, a)].iter().all(|(u, v)| dot(cross(sub(*v, *u), sub(foot, *u)), n) >= 0.0);
    if inside {
        return foot;
    }
    [on(a, b), on(b, c), on(c, a)].into_iter().min_by(|u, v| len(sub(p, *u)).total_cmp(&len(sub(p, *v)))).unwrap()
}

impl Shape {
    fn gradient(&self, points: &[P3], x: &Pose) -> [f64; 6] {
        let mut g = [0.0; 6];
        for p in points {
            let y = put(x, *p);
            let triangle = |f: &[u64; 3]| f.map(|i| self.points[i as usize]);
            let feet = self.faces.iter().map(|f| sub(y, nearest(y, triangle(f))));
            let v = feet.min_by(|a, b| dot(*a, *a).total_cmp(&dot(*b, *b))).unwrap();
            let m = cross(y, v);
            for k in 0..3 {
                g[k] += v[k];
                g[k + 3] += m[k];
            }
        }
        g
    }
    /// The minimum next to `x`, and the length of the last step to it.
    fn minimum(&self, points: &[P3], mut x: Pose) -> (Pose, f64) {
        let moved = |x: &Pose, d: [f64; 6]| {
            let r = turn([d[3], d[4], d[5]]);
            (times(&r, &x.0), put(&(r, [d[0], d[1], d[2]]), x.1))
        };
        let mut last = 0.0;
        for _ in 0..12 {
            let columns: [[f64; 6]; 6] = from_fn(|j| {
                let h = |h: f64| self.gradient(points, &moved(&x, from_fn(|i| if i == j { h } else { 0.0 })));
                let (up, down) = (h(1e-8), h(-1e-8));
                from_fn(|i| (up[i] - down[i]) / 2e-8)
            });
            let g = self.gradient(points, &x);
            let mut a: [[f64; 7]; 6] = from_fn(|i| from_fn(|j| if j < 6 { columns[j][i] } else { -g[i] }));
            for i in 0..6 {
                let pivot = (i..6).max_by(|u, v| a[*u][i].abs().total_cmp(&a[*v][i].abs())).unwrap();
                a.swap(i, pivot);
                for u in (0..6).filter(|u| *u != i) {
                    let part = a[u][i] / a[i][i];
                    let row = a[i];
                    a[u].iter_mut().zip(row).for_each(|(z, y)| *z -= part * y);
                }
            }
            let d: [f64; 6] = from_fn(|i| a[i][6] / a[i][i]);
            last = d.iter().fold(0.0, |m: f64, z| m.max(z.abs()));
            x = moved(&x, d);
        }
        (x, last)
    }
    fn fit(&self, points: &[P3], metric: Metric, stop: StopCriteria) -> Result<BestfitOutput, BestfitError> {
        self.fit_from(points, metric, stop, DofLocks::NONE, &Rigid::IDENTITY, None)
    }
    fn fit_from(
        &self,
        points: &[P3],
        metric: Metric,
        stop: StopCriteria,
        locks: DofLocks,
        start: &Rigid,
        patches: Option<&[u64]>,
    ) -> Result<BestfitOutput, BestfitError> {
        let frame = FrameRef::from_bytes([7; 16]);
        let mesh = Mesh::from_points(frame, &self.points, &self.faces).unwrap();
        let bvh = PrimitiveBvh::build(&mesh, &(0..self.faces.len() as u64).collect::<Vec<_>>(), 1).unwrap();
        let target = SignTarget::new(MeshTarget::new(&mesh, &bvh).unwrap()).unwrap();
        let tree = FrameTree::new();
        let ctx = FrameContext { tree: &tree, parent: FrameId::WORLD };
        let equal = WeightSpec::default();
        let cs = validate(locks, LockFrameRef::Parent, &ctx, start, &equal, points.len()).unwrap();
        let params = BestfitParams {
            frame,
            scope: Scope { measured: None, patches },
            metric,
            constraints: &cs,
            outlier: None,
            stop,
            max_corr_distance: None,
            threads: 1,
            cond_threshold: Threshold::DEFAULT,
        };
        let points = PointSet::from_points(frame, points).unwrap();
        bestfit(&points, Reference::Mesh(&target), &params, &AtomicBool::new(false))
    }
    /// Whether the run ended `ok`. If so it has to be at the minimum, as near as it says.
    fn check(&self, points: &[P3], tol: f64, what: &str) -> bool {
        let stop = StopCriteria { translation_tol: tol, rotation_tol: tol, ..StopCriteria::default() };
        let out = self.fit(points, Metric::PointToPoint, stop).unwrap();
        let Some(end) = out.final_pose() else { return false };
        let end = (end.pose().r(), end.pose().t());
        let (best, step) = self.minimum(points, end);
        assert!(step < 1e-13, "{what}: no answer to compare with, {step:e}");
        let back = times(&end.0, &inverse(&best).0);
        let angle = len([back[2][1] - back[1][2], back[0][2] - back[2][0], back[1][0] - back[0][1]]) / 2.0;
        let (shift, rest) = (len(sub(end.1, best.1)), out.rest().unwrap());
        assert!(shift <= tol && angle <= tol, "{what}: {shift:e} {angle:e}");
        assert!(shift <= rest.translation + 1e-14 && angle <= rest.rotation + 1e-14, "{what}: {shift:e} of {rest:?}");
        true
    }
}

const HALF: P3 = [0.05, 0.04, 0.03];

/// A box whose top is a roof: its ridge runs along Y and its sides fall by `slope`.
fn roof(slope: f64) -> Shape {
    let [x, y, z] = HALF;
    let low = z - x * slope;
    let mut points = Vec::new();
    for (z, _) in [(-z, 0), (low, 1)] {
        points.extend([[-x, -y, z], [x, -y, z], [-x, y, z], [x, y, z]]);
    }
    points.extend([[0.0, -y, z], [0.0, y, z]]);
    let sides = [[0, 2, 1], [1, 2, 3], [1, 3, 5], [3, 7, 5], [0, 4, 2], [2, 4, 6]];
    let top = [[4, 8, 6], [8, 9, 6], [8, 5, 9], [5, 7, 9]];
    let ends = [[0, 1, 8], [0, 8, 4], [1, 5, 8], [2, 9, 3], [2, 6, 9], [3, 9, 7]];
    Shape { points, faces: [&sides[..], &top, &ends].concat() }
}

/// An edge between faces that are nearly in one plane, as every finely meshed surface has them. The vectors to the
/// ridge are all but along its normal, and to take them for that has another minimum.
#[test]
fn a_shallow_edge_does_not_change_the_minimum() {
    let mut ok = 0;
    for (slope, high) in [(1e-3, 1e-3), (2e-3, 1e-3), (1e-3, 1e-4), (2e-2, 1e-3)] {
        let shape = roof(slope);
        let mut points = Vec::new();
        for a in [-1.0, 1.0] {
            for b in [-1.0, 1.0] {
                for c in [-1.0, 1.0] {
                    points.push([c * (HALF[0] + high), 0.03 * a, 0.02 * b]);
                    points.push([0.04 * a, c * (HALF[1] + high), 0.02 * b]);
                }
                points.push([0.04 * a, 0.03 * b, -HALF[2] - high]);
                points.push([0.02 * a, 0.03 * b, -HALF[2] - high]);
            }
        }
        // Above the ridge, a little to one side.
        points.extend((0..10).map(|k| [0.6 * high * slope, -0.035 + 0.07 * f64::from(k) / 9.0, HALF[2] + high]));
        for seed in 0..5 {
            let start = inverse(&Dice(seed + 900).pose(0.01, 5e-4));
            let points: Vec<P3> = points.iter().map(|p| put(&start, *p)).collect();
            ok += u32::from(shape.check(&points, 1e-9, &format!("slope {slope}, seed {seed}")));
        }
    }
    assert_eq!(ok, 20);
}

/// Half of the points lie beyond an edge, by less than the distance from the faces. They used to go round in circles.
#[test]
fn points_beyond_edges_converge() {
    let shape = roof(0.0);
    let mut ok = 0;
    for (beyond, high, tol) in [(1e-6, 1e-3, 1e-9), (1e-7, 1e-4, 1e-9), (1e-4, 1e-3, 1e-9), (1e-7, 1e-4, 1e-6)] {
        for seed in 0..15 {
            let mut dice = Dice(131 * seed + 7);
            let start = inverse(&dice.pose(0.02, 1e-3));
            let points: Vec<P3> = (0..[10, 24, 60][seed as usize % 3])
                .map(|n| {
                    let k = (3.0 * dice.next()) as usize;
                    let mut p: P3 = from_fn(|i| 0.9 * HALF[i] * dice.side());
                    p[k] = (HALF[k] + high * dice.next()).copysign(dice.side());
                    if n % 2 == 0 {
                        let e = (k + 1) % 3;
                        p[e] = (HALF[e] + beyond * dice.next()).copysign(dice.side());
                    }
                    put(&start, p)
                })
                .collect();
            ok += u32::from(shape.check(&points, tol, &format!("beyond {beyond:e}, tol {tol:e}, seed {seed}")));
        }
    }
    assert_eq!(ok, 60);
}

/// Points on all sides, with 20 um of noise far from the origin. Near it, some of them are inside the box and as near
/// to one side as to the next, by `apart`: they go over to it when the part moves by that much. That is no reason to call the part loose.
#[test]
fn a_scan_far_from_the_origin_and_points_between_two_sides_converge() {
    let shape = roof(0.0);
    for (centre, apart, noise, tol) in [
        ([0.0; 3], 1e-7, 2e-7, 1e-9),
        ([100.0, -70.0, 50.0], 0.01, 2e-5, 1e-9),
        ([300.0, -200.0, 250.0], 0.01, 2e-5, 1e-6),
    ] {
        let there =
            Shape { points: shape.points.iter().map(|p| off(*p, centre, 1.0)).collect(), faces: shape.faces.clone() };
        for seed in 0..15 {
            let what = format!("centre {centre:?}, seed {seed}");
            let mut dice = Dice(977 * seed + 3);
            let start = inverse(&dice.pose(5e-3, 5e-4));
            let points: Vec<P3> = (0..90)
                .map(|n| {
                    let (k, e) = (n % 3, (n + 1) % 3);
                    let mut p: P3 = from_fn(|i| 0.9 * HALF[i] * dice.side());
                    p[k] = (HALF[k] + noise * dice.side()).copysign(dice.side());
                    if n < 4 {
                        let deep = 1e-4 * dice.next();
                        p[k] = HALF[k] - deep;
                        p[e] = HALF[e] - deep - apart;
                    }
                    put(&start, p)
                })
                .collect();
            let moved: Vec<P3> = points.iter().map(|p| off(*p, centre, 1.0)).collect();
            let stop = StopCriteria { translation_tol: tol, rotation_tol: tol, ..StopCriteria::default() };
            let out = there.fit(&moved, Metric::PointToPoint, stop).unwrap();
            let pose =
                out.final_pose().unwrap_or_else(|| panic!("{what}: {} {:?}", out.verdict(), out.advice())).pose();
            let turned = (pose.r(), [0.0; 3]);
            let end = (pose.r(), off(off(put(&turned, centre), pose.t(), 1.0), centre, -1.0));
            let (best, step) = shape.minimum(&points, end);
            assert!(step < 1e-13, "{what}: no answer to compare with, {step:e}");
            let shift = len(sub(end.1, best.1));
            assert!(shift <= tol && shift <= out.rest().unwrap().translation, "{what}: {shift:e} of {:?}", out.rest());
        }
    }
}

/// A try of the faster step that ends in an error is no error of the run. With 1 mm of noise on this saddle the
/// step can throw all points off the face.
#[test]
fn a_failed_try_does_not_end_the_run() {
    let (n, half) = (24, 0.05);
    let height = |x: f64, y: f64| -(x * x + y * y) / 0.4 + x * y + 0.5 * x * x;
    let at = |i: usize| -half + 2.0 * half * i as f64 / n as f64;
    let id = |i: usize, j: usize| (i * (n + 1) + j) as u64;
    let cells = (0..n * n).map(|k| (k / n, k % n));
    let shape = Shape {
        points: (0..(n + 1) * (n + 1))
            .map(|k| (at(k / (n + 1)), at(k % (n + 1))))
            .map(|(x, y)| [x, y, height(x, y)])
            .collect(),
        faces: cells
            .flat_map(|(i, j)| [[id(i, j), id(i + 1, j), id(i + 1, j + 1)], [id(i, j), id(i + 1, j + 1), id(i, j + 1)]])
            .collect(),
    };
    for seed in 0..40 {
        let mut dice = Dice(13 * seed + 5);
        let start = inverse(&dice.pose(0.02, 1e-3));
        let points: Vec<P3> = (0..60)
            .map(|_| {
                let (x, y) = (0.8 * half * dice.side(), 0.8 * half * dice.side());
                put(&start, [x + 1e-3 * dice.side(), y + 1e-3 * dice.side(), height(x, y) + 2e-3 * dice.side()])
            })
            .collect();
        let out = shape.fit(&points, Metric::PointToPoint, StopCriteria::default());
        assert!(out.is_ok(), "seed {seed}: {:?}", out.err());
    }
}

/// Points a little before an edge and above it: beyond the edge they would hold the part, here they do not. Only the
/// points on the sides, which fall by 0.02, hold it. By symmetry the answer is 0.
#[test]
fn an_edge_nearby_does_not_hold_the_part() {
    let (x, y, fall) = (0.03, 0.01, 0.02);
    let mut points = Vec::new();
    for x in [-x, x] {
        points.extend([(-2.0, -1.0), (-1.0, 0.0), (1.0, 0.0), (2.0, -1.0)].map(|(a, b)| [x, a * y, b * y * fall]));
    }
    let shape = Shape { points, faces: (0..3).flat_map(|k| [[k, 4 + k, k + 1], [k + 1, 4 + k, 5 + k]]).collect() };
    for near in [0, 1, 10] {
        for from in [2e-8, 4e-8] {
            let row = |n: u32, x0: f64, step: f64| (0..n).map(move |k| x0 + step * f64::from(k));
            let points: Vec<P3> = [-1.0, 1.0]
                .into_iter()
                .flat_map(|s| {
                    let sides = row(10, -0.02, 0.004).map(move |x| [x, s * 1.5 * y, -0.5 * y * fall]);
                    let top = row(10, -0.02, 0.004).map(move |x| [x, s * 0.5 * y, 0.0]);
                    let edge = row(near, -0.015, 0.003).map(move |x| [x, s * (y - 5e-8), 1e-5]);
                    sides.chain(top).chain(edge)
                })
                .collect();
            let start = Rigid::new([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [0.0, from, 0.0]).unwrap();
            let locks = DofLocks::from_bits(0b11_1101).unwrap();
            for metric in [Metric::PointToPlane, Metric::PointToPoint] {
                let out = shape.fit_from(&points, metric, StopCriteria::default(), locks, &start, None).unwrap();
                let pose = out.final_pose().unwrap_or_else(|| panic!("{near} {metric:?}: {}", out.verdict())).pose();
                assert!(pose.t()[1].abs() <= 1e-15, "{near} {metric:?}: {:e}", pose.t()[1]);
            }
        }
    }
}

/// A box scanned as a grid on every side, so that rows of points lie on its edges and points on its corners. With
/// noise half of these are outside. `point_to_plane` used to go back and forth between two poses.
#[test]
fn points_on_sharp_edges_converge() {
    let shape = roof(0.0);
    for n in [1usize, 4] {
        for noise in [0.0, 3e-9, 1e-7, 1e-6, 1e-4] {
            for seed in 0..8 {
                let mut dice = Dice(31 * seed + 5);
                let start = inverse(&dice.pose(0.01, 1e-3));
                let at = |i: usize| 2.0 * i as f64 / n as f64 - 1.0;
                let mut points: Vec<P3> = Vec::new();
                for cell in 0..6 * (n + 1) * (n + 1) {
                    let (side, i, j) = (cell % 6, cell / 6 % (n + 1), cell / 6 / (n + 1));
                    let (k, sign) = (side / 2, if side % 2 == 0 { -1.0 } else { 1.0 });
                    let mut p = [0.0; 3];
                    p[k] = sign * HALF[k];
                    p[(k + 1) % 3] = at(i) * HALF[(k + 1) % 3];
                    p[(k + 2) % 3] = at(j) * HALF[(k + 2) % 3];
                    points.push(put(&start, p.map(|x| x + noise * dice.side())));
                }
                for metric in [Metric::PointToPlane, Metric::PointToPoint] {
                    let what = format!("{metric:?} {n} {noise:e} {seed}");
                    let out = shape.fit(&points, metric, StopCriteria::default()).unwrap();
                    let end = out.final_pose().unwrap_or_else(|| panic!("{what}: {}", out.verdict())).pose();
                    let end = (end.r(), end.t());
                    // Inside a corner a point can go to any of three sides, so there are many minima, and they lie
                    // on kinks. At each the sum of the vectors to the feet, and of their moments, is 0.
                    let pull = shape.gradient(&points, &end).iter().fold(0.0, |m: f64, x| m.max(x.abs()));
                    assert!(pull <= 1e-10 * points.len() as f64, "{what}: {pull:e}");
                }
            }
        }
    }
}

/// The points are the corners of a mesh, so the pull on them has a kink in every direction.
#[test]
fn points_on_the_corners_of_a_mesh_converge() {
    for cells in [4usize, 6, 12] {
        let at = |i: usize| 0.06 * (i as f64 / cells as f64 - 0.5);
        let id = |i: usize, j: usize| (i * (cells + 1) + j) as u64;
        let all = (0..(cells + 1) * (cells + 1)).map(|k| (at(k / (cells + 1)), at(k % (cells + 1))));
        // A saddle and a slope, so that no motion leaves it as it is.
        let points: Vec<P3> = all.map(|(x, y)| [x, y, 2.0 * x * x - 3.0 * x * y + 40.0 * y * y * x]).collect();
        let square = |k: usize| {
            let (i, j) = (k / cells, k % cells);
            [[id(i, j), id(i + 1, j), id(i, j + 1)], [id(i, j + 1), id(i + 1, j), id(i + 1, j + 1)]]
        };
        let shape = Shape { points: points.clone(), faces: (0..cells * cells).flat_map(square).collect() };
        let inner: Vec<P3> = points.into_iter().filter(|p| p[0].abs() < 0.027 && p[1].abs() < 0.027).collect();
        for metric in [Metric::PointToPlane, Metric::PointToPoint] {
            let mut open = 0;
            for seed in 0..60 {
                let start = inverse(&Dice(7919 * seed + 5).pose(1e-3, 1e-4));
                let moved: Vec<P3> = inner.iter().map(|p| put(&start, *p)).collect();
                let out = shape.fit(&moved, metric, StopCriteria::default()).unwrap();
                let Some(end) = out.final_pose() else {
                    open += 1;
                    continue;
                };
                let end = (end.pose().r(), end.pose().t());
                let off = moved.iter().zip(&inner).map(|(p, q)| len(sub(put(&end, *p), *q))).fold(0.0, f64::max);
                assert!(off <= 1e-9, "{metric:?} {cells} {seed}: {off:e}");
            }
            assert!(open <= 1, "{metric:?} {cells}: {open} of 60");
        }
    }
}

/// Aligned to the top and one side only, points beyond the other borders of the top say how high they are and nothing
/// else. They must not pull the part in, as they would at an edge.
#[test]
fn points_beyond_the_patches_do_not_pull() {
    let shape = roof(0.0);
    let of = |k: usize| {
        let on = |f: &[u64; 3]| f.iter().all(|v| (shape.points[*v as usize][k] - HALF[k]).abs() < 1e-9);
        (0..shape.faces.len()).filter(|i| on(&shape.faces[*i])).map(|i| i as u64).collect::<Vec<_>>()
    };
    let mut patches = [of(0), of(2)].concat();
    patches.sort_unstable();
    assert!(patches.len() >= 4);
    let grid = (0..36).map(|k| (f64::from(k % 6) / 5.0, f64::from(k / 6) / 5.0));
    // The top is scanned 5 mm too far towards -X.
    let points: Vec<P3> = grid
        .flat_map(|(a, b)| {
            [[-0.055 + 0.1 * a, -0.035 + 0.07 * b, HALF[2]], [HALF[0], -0.035 + 0.07 * a, -0.025 + 0.05 * b]]
        })
        .collect();
    let start = Rigid::new([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [2e-4, 0.0, -1e-4]).unwrap();
    let locks = DofLocks::from_bits(0b00_0010).unwrap();
    let out = shape.fit_from(&points, Metric::PointToPlane, StopCriteria::default(), locks, &start, Some(&patches));
    let out = out.unwrap();
    let pose = out.final_pose().unwrap_or_else(|| panic!("{} {:?}", out.verdict(), out.advice())).pose();
    assert!(pose.t().iter().all(|x| x.abs() < 1e-12), "{:?}", pose.t());
}

/// A box of 100 x 60 x 40 mm and a scan of it with n x n squares on each side, whose points lie on the edges too. The
/// files are binary STL, so the coordinates have single precision in millimetres. With n = 1, 2 and 4 point to plane
/// ran for all its iterations, though the fit was right to 1e-9 m.
#[test]
fn an_stl_scan_of_a_box_converges() {
    let stl = |p: P3| p.map(|x| f64::from((x * 1e3) as f32) * 1e-3);
    let size = [0.1, 0.06, 0.04];
    let corners = (0..8).map(|k| stl(from_fn(|i| if k >> i & 1 == 1 { size[i] } else { 0.0 }))).collect();
    let side = [[0u64, 2, 1], [1, 2, 3], [4, 5, 6], [5, 7, 6], [0, 1, 4], [1, 5, 4], [2, 6, 3], [3, 6, 7]];
    let ends = [[0u64, 4, 2], [2, 4, 6], [1, 3, 5], [3, 7, 5]];
    let nominal = Shape { points: corners, faces: [&side[..], &ends].concat() };
    let (s, c) = 0.004f64.sin_cos();
    let moved: Pose = ([[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]], [4e-4, -3e-4, 2e-4]);
    for n in [1usize, 2, 3, 4, 20] {
        let mut points: Vec<P3> = Vec::new();
        for i in 0..=n {
            for j in 0..=n {
                for k in (0..=n).filter(|k| [i, j, *k].iter().any(|x| *x == 0 || *x == n)) {
                    points.push([i, j, k].map(|x| x as f64 / n as f64));
                }
            }
        }
        let scan: Vec<P3> = points.iter().map(|p| stl(put(&moved, from_fn(|i| p[i] * size[i])))).collect();
        for metric in [Metric::PointToPlane, Metric::PointToPoint] {
            let out = nominal.fit(&scan, metric, StopCriteria::default()).unwrap();
            let what = format!("{n} {metric:?}: {} after {}", out.verdict(), out.last_iteration());
            let end = out.final_pose().unwrap_or_else(|| panic!("{what}")).pose();
            let end = (end.r(), end.t());
            let off = scan.iter().zip(&points).map(|(p, q)| len(sub(put(&end, *p), from_fn(|i| q[i] * size[i]))));
            // Single precision is worth 4e-9 m at 100 mm.
            assert!(off.fold(0.0, f64::max) < 1.5e-8 && out.last_iteration() <= 12, "{what}");
        }
    }
}

/// The box with [`HALF`] as a body. The plane of its top lies `gap` lower than its edges, as in many exchanged files.
fn box_body(gap: f64) -> Body {
    let mut b = BodyBuilder::new(*b"aln-bfit-edges-1");
    let corner = |k: usize| -> P3 { from_fn(|i| if k >> i & 1 == 1 { HALF[i] } else { -HALF[i] }) };
    let unit = |i: usize| -> P3 { from_fn(|k| f64::from(u8::from(k == i))) };
    let v: Vec<_> = (0..8).map(|k| b.add_vertex(corner(k), None)).collect();
    let mut edges = Vec::new();
    for (k, i) in (0..24).map(|n| (n / 3, n % 3)).filter(|(k, i)| k >> i & 1 == 0) {
        let frame = CadFrame { origin: corner(k), axis: unit((i + 1) % 3), ref_dir: unit(i) };
        let line = CurveDef::analytic(CurveParams::Line { frame }).unwrap();
        edges.push((k, k | 1 << i, b.add_edge(Some(line), v[k], v[k | 1 << i], [0.0, 2.0 * HALF[i]], None)));
    }
    let mut faces = Vec::new();
    for (a, up) in (0..6).map(|n| (n / 2, n % 2)) {
        let (u, w) = ((a + 1) % 3, (a + 2) % 3);
        let mut ring = [0, 1 << u, 1 << u | 1 << w, 1 << w].map(|k| k | up << a);
        if up == 0 {
            ring.reverse();
        }
        let sides = (0..4).map(|k| (ring[k], ring[(k + 1) % 4]));
        let coedges = sides.map(|(from, to)| {
            let same = edges.iter().find(|e| (e.0, e.1) == (from, to));
            let e = same.or_else(|| edges.iter().find(|e| (e.0, e.1) == (to, from))).unwrap();
            // Only the top needs its curves given: the others lie on their planes.
            let trim = (a == 2 && up == 1).then(|| {
                let (p, q) = (corner(e.0), corner(e.1));
                let d = [q[0] - p[0], q[1] - p[1]];
                Curve2::line([p[0], p[1]], d.map(|x| x / d[0].hypot(d[1]))).unwrap()
            });
            b.add_coedge(e.2, if same.is_some() { Sense::Same } else { Sense::Reversed }, trim, None)
        });
        let ring = coedges.collect();
        let ring = b.add_loop(ring, true, None);
        let mut origin = unit(a).map(|x| if up == 1 { x * HALF[a] } else { -x * HALF[a] });
        origin[2] -= if (a, up) == (2, 1) { gap } else { 0.0 };
        let axis = unit(a).map(|x| if up == 1 { x } else { -x });
        let plane = SurfaceDef::analytic(SurfaceParams::Plane { frame: CadFrame { origin, axis, ref_dir: unit(u) } });
        faces.push(b.add_face(plane.unwrap(), Sense::Same, vec![ring], None));
    }
    b.add_shell(faces, true);
    b.build().unwrap()
}

/// A face that misses its edge by more than a micrometre is no reason to refuse the fit. And the squares of the
/// residuals in the report add up to what was made smallest, also with points on the edges.
#[test]
fn a_body_with_gaps_is_no_refusal_and_the_report_adds_up() {
    let frame = FrameRef::from_bytes([7; 16]);
    for gap in [0.0, 2e-6, 5e-5] {
        let body = box_body(gap);
        let target = BodyTarget::new(&body, frame).unwrap();
        let cad = CadReference::new(target.set()).unwrap();
        for seed in 0..3 {
            let mut dice = Dice(97 * seed + 1);
            let start = inverse(&dice.pose(5e-3, 5e-4));
            let points: Vec<P3> = (0..600)
                .map(|n| {
                    let mut p: P3 = from_fn(|i| HALF[i] * dice.side());
                    p[n % 3] = HALF[n % 3].copysign(dice.side());
                    if n % 5 == 0 {
                        p[(n + 1) % 3] = HALF[(n + 1) % 3].copysign(dice.side());
                    }
                    put(&start, p.map(|x| x + 2e-5 * dice.side()))
                })
                .collect();
            let tree = FrameTree::new();
            let ctx = FrameContext { tree: &tree, parent: FrameId::WORLD };
            let equal = WeightSpec::default();
            let (locks, at) = (DofLocks::NONE, LockFrameRef::Parent);
            let cs = validate(locks, at, &ctx, &Rigid::IDENTITY, &equal, points.len()).unwrap();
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
                let out = bestfit(&set, Reference::Cad(&cad), &params, &AtomicBool::new(false));
                let out = out.unwrap_or_else(|e| panic!("{metric:?}, gap {gap:e}: {e}"));
                assert!(out.final_pose().is_some(), "{metric:?}, gap {gap:e}, seed {seed}: {}", out.verdict());
                let sum: f64 = out.report().entries(0, 600).map(|e| e.residual.value().powi(2)).sum();
                let least = out.iterations().last().unwrap().objective;
                assert!((sum - least).abs() <= 1e-9 * least, "{metric:?}, gap {gap:e}: {sum:e} {least:e}");
            }
        }
    }
}
