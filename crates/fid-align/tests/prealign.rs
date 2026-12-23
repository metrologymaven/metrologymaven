//! ALN.PRE.GLOBAL.HYPO, ALN.PRE.GLOBAL.SCORE and ALN.PRE.GLOBAL.CMD on parts made here. The true poses are
//! planted. The success rate over many parts belongs to ALN.PRE.CORPUS.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_align::{
    rps_run::{Actor, Cloud, Sources, Surface},
    runs::{prealign, PrealignParams, BESTFIT_CMD, PREALIGN_CMD},
    workspace::Workspace,
    AlignmentStatus, PrincipalKind,
};
use fid_align_solve::{
    pre_ambig::{AmbigKind, Symmetry},
    pre_hypo::{generate, HypoParams, Hypothesis, CONSENSUS_ID, NO_MATCHES, PRINCIPAL_AXES_ID},
    pre_sample::{sample, PointView, SampleParams, SampleSource, SampledCloud},
    pre_score::{score, ScoreParams, Scored},
    Reference,
};
use fid_canon::{digest_bytes, parse, CValue as V};
use fid_geo_dist::{MeshTarget, SignTarget};
use fid_geo_frame::Rigid;
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{digest_mesh, digest_point_set, FrameRef, Mesh, PointSet};
use fid_num::rng::{Address, Cursor};
use fid_uuid::Uuid;
use std::sync::Arc;

/// Nobody cancels.
static GO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
type P3 = [f64; 3];
/// Coarse, so that a debug build stays quick: some 900 samples on a side.
const VOXEL: f64 = 0.004;

fn world() -> FrameRef {
    FrameRef::from_bytes([0; 16])
}
fn surface(points: &[P3], faces: &[[u64; 3]]) -> Surface {
    let mesh = Mesh::from_points(world(), points, faces).unwrap();
    let bvh = PrimitiveBvh::build(&mesh, &(0..mesh.triangle_count()).collect::<Vec<_>>(), 1).unwrap();
    Surface { digest: digest_mesh(&mesh).into(), mesh, bvh, frame: world() }
}
/// A profile in the xz plane, split into triangles as given, pushed along y.
fn prism(profile: &[[f64; 2]], caps: &[[u64; 3]], depth: f64) -> Surface {
    let n = profile.len() as u64;
    let points: Vec<P3> = [0.0, depth].iter().flat_map(|y| profile.iter().map(|[x, z]| [*x, *y, *z])).collect();
    let mut faces: Vec<[u64; 3]> = caps.iter().flat_map(|[a, b, c]| [[*a, *b, *c], [a + n, c + n, b + n]]).collect();
    for i in 0..n {
        let j = (i + 1) % n;
        faces.extend([[i, j + n, j], [i, i + n, j + n]]);
    }
    surface(&points, &faces)
}
/// An angle bracket with legs of 90 and 50 mm: no symmetry but the mirror across its middle, which no
/// rotation reproduces.
fn bracket() -> Surface {
    let profile = [[0.0, 0.0], [0.09, 0.0], [0.09, 0.012], [0.02, 0.012], [0.02, 0.05], [0.0, 0.05]];
    prism(&profile, &[[0, 1, 2], [0, 2, 3], [0, 3, 4], [0, 4, 5]], 0.04)
}
/// A block of 90 x 40 x 24 mm: half a turn about each axis takes it onto itself.
fn block() -> Surface {
    prism(&[[-0.045, -0.012], [0.045, -0.012], [0.045, 0.012], [-0.045, 0.012]], &[[0, 1, 2], [0, 2, 3]], 0.04)
}
/// `n` points spread evenly over the surface, with uniform noise of `noise` metres on each axis.
fn scan(s: &Surface, n: usize, seed: u64, noise: f64) -> Vec<P3> {
    let mut c = Cursor::new(Address { seed, stream: 7 }, 0);
    let at = |i: u64| s.mesh.vertices().point(i).unwrap();
    let triangles: Vec<[P3; 3]> = s.mesh.triangles().map(|t| t.map(at)).collect();
    let area = |[a, b, c]: &[P3; 3]| {
        let (u, v): (P3, P3) = (std::array::from_fn(|k| b[k] - a[k]), std::array::from_fn(|k| c[k] - a[k]));
        let w = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        w.iter().map(|x| x * x).sum::<f64>().sqrt()
    };
    let total: f64 = triangles.iter().map(area).sum();
    (0..n)
        .map(|_| {
            let mut left = c.uniform_f64() * total;
            let hit = |t: &&[P3; 3]| {
                left -= area(t);
                left < 0.0
            };
            let [p, q, r] = triangles.iter().find(hit).unwrap_or(&triangles[0]);
            let (a, b) = (c.uniform_f64().sqrt(), c.uniform_f64());
            std::array::from_fn(|k| {
                (1.0 - a) * p[k] + a * (1.0 - b) * q[k] + a * b * r[k] + noise * (2.0 * c.uniform_f64() - 1.0)
            })
        })
        .collect()
}
/// The rotation of a unit quaternion along `q`, then a shift: where the scan was put.
fn pose(q: [f64; 4], t: P3) -> Rigid {
    let n = q.iter().map(|x| x * x).sum::<f64>().sqrt();
    let [w, x, y, z] = q.map(|v| v / n);
    let r = [
        [1. - 2. * (y * y + z * z), 2. * (x * y - w * z), 2. * (x * z + w * y)],
        [2. * (x * y + w * z), 1. - 2. * (x * x + z * z), 2. * (y * z - w * x)],
        [2. * (x * z - w * y), 2. * (y * z + w * x), 1. - 2. * (x * x + y * y)],
    ];
    Rigid::new(r, t).unwrap()
}
const POSES: [([f64; 4], P3); 3] = [
    ([0.3, -0.7, 0.2, 0.6], [0.4, -0.2, 0.1]),
    ([-0.1, 0.2, 0.9, -0.3], [-0.3, 0.05, 0.25]),
    ([0.8, 0.5, -0.1, 0.4], [0.0, 0.3, -0.4]),
];
fn apply(p: &Rigid, x: P3) -> P3 {
    std::array::from_fn(|i| (0..3).map(|k| p.r()[i][k] * x[k]).sum::<f64>() + p.t()[i])
}
/// The inverse of a pose, by hand.
fn undo(p: &Rigid) -> Rigid {
    let r: [P3; 3] = std::array::from_fn(|i| std::array::from_fn(|k| p.r()[k][i]));
    Rigid::new(r, std::array::from_fn(|i| -(0..3).map(|k| r[i][k] * p.t()[k]).sum::<f64>())).unwrap()
}
/// The shift at the middle of the part and the angle between two poses.
fn apart(a: &Rigid, b: &Rigid, middle: P3) -> (f64, f64) {
    let (x, y) = (apply(a, middle), apply(b, middle));
    let shift = (0..3).map(|k| (x[k] - y[k]).powi(2)).sum::<f64>().sqrt();
    let trace: f64 = (0..9).map(|k| a.r()[k / 3][k % 3] * b.r()[k / 3][k % 3]).sum();
    (shift, ((trace - 1.0) / 2.0).clamp(-1.0, 1.0).acos())
}
fn set(points: &[P3]) -> PointSet {
    PointSet::from_points(world(), points).unwrap()
}
fn sampled(points: &[P3], part: &Surface) -> (SampledCloud, SampledCloud) {
    let extent = part.mesh.aabb().unwrap();
    let points = set(points);
    let from = SampleSource::Cloud(PointView::of_set(&points));
    let a = sample(&from, &SampleParams::measured(extent).with_voxel(VOXEL), 1).unwrap();
    let to = SampleParams::reference(extent).with_voxel(VOXEL);
    (a, sample(&SampleSource::Mesh(&part.mesh), &to, 1).unwrap())
}
fn judged(list: &[Hypothesis], a: &SampledCloud, part: &Surface, params: &ScoreParams) -> Scored {
    let target = SignTarget::new(MeshTarget::new(&part.mesh, &part.bvh).unwrap()).unwrap();
    score(list, a, Reference::Mesh(&target), world(), &part.mesh.aabb().unwrap(), params, &GO).unwrap()
}

/// HYPO AC-1, AC-2 and SCORE AC-1, AC-3, AC-4 for scans without noise in three places.
#[test]
fn a_hypothesis_is_near_and_the_best_candidate_is_the_pose() {
    let part = bracket();
    let still = scan(&part, 6000, 3, 0.0);
    let mut bytes = Vec::new();
    for (q, t) in POSES {
        let there = pose(q, t);
        let truth = undo(&there);
        let (a, b) = sampled(&still.iter().map(|p| apply(&there, *p)).collect::<Vec<_>>(), &part);
        // The middle of the scan as it lies: where a wrong rotation shifts least.
        let middle = apply(&there, [0.045, 0.02, 0.025]);
        let found = generate(&a, &b, &HypoParams::default(), 1).unwrap();
        assert!(found.matches >= 3 && found.warnings.is_empty());
        let eight = &found.list[..8];
        assert!(
            eight.iter().all(|h| h.method == CONSENSUS_ID) && eight.windows(2).all(|w| w[0].inliers >= w[1].inliers)
        );
        let near = |h: &Hypothesis| {
            let (shift, angle) = apart(&h.pose, &truth, middle);
            shift <= 2.0 * VOXEL && angle.to_degrees() <= 2.0
        };
        assert!(found.list.iter().take(8).any(near), "{q:?}");
        assert_eq!(found, generate(&a, &b, &HypoParams { threads: 8, ..Default::default() }, 1).unwrap());
        assert_ne!(found.list, generate(&a, &b, &HypoParams::default(), 2).unwrap().list);

        let three = judged(&found.list, &a, &part, &ScoreParams { k: 3, threads: 4, ..Default::default() });
        let one = judged(&found.list, &a, &part, &ScoreParams { k: 3, ..Default::default() });
        assert_eq!((&three, three.candidates.len()), (&one, 3));
        assert!(three.candidates.windows(2).all(|w| w[0].candidate.score >= w[1].candidate.score));
        let best = three.candidates[0];
        let (shift, angle) = apart(&best.candidate.pose, &truth, middle);
        assert!(shift < 1e-4 && angle.to_degrees() < 0.1, "{shift:e} {angle:e}");
        assert!(best.candidate.inlier_fraction >= 0.95 && best.trimmed_rms_m < 1e-5);
        for h in &found.list {
            bytes.extend(h.inliers.to_le_bytes());
            bytes.extend(h.pose.r().iter().flatten().chain(&h.pose.t()).flat_map(|x| x.to_le_bytes()));
        }
        for c in &three.candidates {
            bytes.extend(
                c.candidate.pose.r().iter().flatten().chain(&c.candidate.pose.t()).flat_map(|x| x.to_le_bytes()),
            );
        }
    }
    // Pinned from x86-64 Linux, so that a run on any other platform is compared with it.
    assert_eq!(
        digest_bytes(&bytes).to_string(),
        "sha256:b4116fb4ddaddd27df7d1794eb76b45b5ce830116236814204df186790fe4609"
    );
}

/// HYPO AC-3, AC-4: a ball has no principal direction, yet the 24 poses are there; without descriptors
/// that match only they are.
#[test]
fn the_principal_axes_are_always_there() {
    let mut c = Cursor::new(Address { seed: 1, stream: 1 }, 0);
    let ball: Vec<P3> = std::iter::repeat_with(|| -> P3 { std::array::from_fn(|_| 2.0 * c.uniform_f64() - 1.0) })
        .filter_map(|v| {
            let n = v.iter().map(|x| x * x).sum::<f64>().sqrt();
            (0.1..1.0).contains(&n).then(|| v.map(|x| 0.02 * x / n))
        })
        .take(3000)
        .collect();
    let points = set(&ball);
    let extent = SampleSource::Cloud(PointView::of_set(&points)).aabb().unwrap();
    let side = |voxel: f64, points: &PointSet| {
        let params = SampleParams::reference(extent).with_voxel(voxel);
        sample(&SampleSource::Cloud(PointView::of_set(points)), &params, 0).unwrap()
    };
    let a = side(0.003, &points);
    let found = generate(&a, &a, &HypoParams::default(), 1).unwrap();
    let axes: Vec<_> = found.list.iter().filter(|h| h.method == PRINCIPAL_AXES_ID).collect();
    assert_eq!(axes.len(), 24);
    for (i, h) in axes.iter().enumerate() {
        let r = h.pose.r();
        let det: f64 = (0..3)
            .map(|i| r[0][i] * (r[1][(i + 1) % 3] * r[2][(i + 2) % 3] - r[1][(i + 2) % 3] * r[2][(i + 1) % 3]))
            .sum();
        assert!((det - 1.0).abs() < 1e-12);
        assert!(axes[..i].iter().all(|o| apart(&o.pose, &h.pose, [0.0; 3]).1 > 1.0), "24 different turns");
    }
    // Far apart, no sample has neighbours to describe it by.
    let lone = side(0.003, &set(&[[0., 0., 0.], [0.5, 0., 0.], [0., 0.7, 0.], [0., 0., 0.9]]));
    let found = generate(&lone, &a, &HypoParams::default(), 1).unwrap();
    assert_eq!((found.list.len(), found.warnings.as_slice()), (24, &[NO_MATCHES][..]));
    let wrong = HypoParams { side_tolerance: 1.0, ..Default::default() };
    assert_eq!(generate(&a, &a, &wrong, 1).unwrap_err().code(), "invalid_params");
}

/// SCORE AC-2 and its refusals.
#[test]
fn twins_are_merged() {
    let part = bracket();
    let (a, _) = sampled(&scan(&part, 4000, 3, 0.0), &part);
    let at = |x: f64| Hypothesis {
        pose: Rigid::new(Rigid::IDENTITY.r(), [x, 0.0, 0.0]).unwrap(),
        inliers: 0,
        method: PRINCIPAL_AXES_ID,
    };
    let out = judged(&[at(0.0), at(0.2 * VOXEL)], &a, &part, &ScoreParams::default());
    assert_eq!((out.candidates.len(), out.merged), (1, 1));
    let target = SignTarget::new(MeshTarget::new(&part.mesh, &part.bvh).unwrap()).unwrap();
    let extent = part.mesh.aabb().unwrap();
    for k in [0, 65] {
        let params = ScoreParams { k, ..Default::default() };
        let e = score(&[at(0.0)], &a, Reference::Mesh(&target), world(), &extent, &params, &GO).unwrap_err();
        assert_eq!(e.code(), "invalid_k");
    }
}

/// A part without a symmetry has one pose, also with noise and with a third of the surface missing. A
/// block has four, and a declared symmetry leaves fewer.
#[test]
fn one_pose_or_all_of_them() {
    let part = bracket();
    let params = PrealignParams { voxel_size: Some(VOXEL), threads: 4, ..Default::default() };
    let there = pose(POSES[0].0, POSES[0].1);
    let mut seen = scan(&part, 9000, 5, 5e-5);
    seen.retain(|p| p[1] < 0.034 && !(p[0] > 0.03 && p[2] < 1e-3));
    let moved: Vec<P3> = seen.iter().map(|p| apply(&there, *p)).collect();
    let out = prealign(&set(&moved), &part, &params, &GO).unwrap();
    assert_eq!(out.outcome.kind(), AmbigKind::Unique);
    let (shift, angle) = apart(&out.taken().unwrap().candidate.pose, &undo(&there), apply(&there, [0.04, 0.02, 0.02]));
    assert!(shift < 1e-4 && angle < 1e-3, "{shift:e} {angle:e}");
    assert_eq!(out.report.len(), out.samples.0);

    let part = block();
    let moved: Vec<P3> = scan(&part, 6000, 5, 0.0).iter().map(|p| apply(&there, *p)).collect();
    let cloud = set(&moved);
    let out = prealign(&cloud, &part, &params, &GO).unwrap();
    assert_eq!((out.outcome.kind(), out.outcome.selected().len()), (AmbigKind::Ambiguous, 4));
    // Asking for one candidate does not make the block have one pose, and all of them stay listed.
    let single = PrealignParams { k: 1, ..params.clone() };
    let out = prealign(&cloud, &part, &single, &GO).unwrap();
    assert_eq!((out.outcome.kind(), out.outcome.selected().len()), (AmbigKind::Ambiguous, 4));
    let mut declared = params.clone();
    declared.hints.symmetry = Some(Symmetry::Rotational { order: 2, axis: [0., 1., 0.], point: [0., 0.02, 0.] });
    let out = prealign(&cloud, &part, &declared, &GO).unwrap();
    assert_eq!((out.outcome.kind(), out.outcome.selected().len()), (AmbigKind::Ambiguous, 2));
}

// ------------------------------------------------------------------ the command

const ACTOR: Actor<'static> = Actor { principal: "user:a", kind: PrincipalKind::Human, session: None };
fn key(n: u8) -> Uuid {
    Uuid::parse(&format!("0190a3b2-0000-7000-8000-0000000000{n:02x}")).unwrap()
}
fn at<'a>(v: &'a V, k: &str) -> &'a V {
    if let V::Obj(o) = v {
        &o[k]
    } else {
        panic!("{v:?}")
    }
}
fn call(more: &str) -> V {
    let (a, b) = (key(1), key(2));
    parse(format!(r#"{{"measured":"{a}","reference":"{b}","voxel_size":0.004{more}}}"#).as_bytes()).unwrap()
}
fn s(t: &str) -> V {
    V::Str(t.into())
}
fn sources(points: &[P3], part: Surface) -> Sources {
    let points = set(points);
    let mut s = Sources { surfaces: Some([(key(2), Arc::new(part))].into()), ..Default::default() };
    s.points.insert(key(1), Arc::new(Cloud { digest: digest_point_set(&points).into(), points }));
    s
}

/// CMD AC-1 to AC-5.
#[test]
fn the_command_records_the_search() {
    let there = pose(POSES[1].0, POSES[1].1);
    let put = |part: &Surface| -> Vec<P3> { scan(part, 6000, 9, 2e-5).iter().map(|p| apply(&there, *p)).collect() };
    let one = sources(&put(&bracket()), bracket());
    let mut w = Workspace::default();
    let made = w.run_solver(PREALIGN_CMD, Some(key(0x10)), &call(r#","seed":1"#), &one, ACTOR).unwrap();
    let a = w.model.get(&key(0x10)).unwrap();
    let fid_geo_frame::Transform::Rigid(got) = a.transform() else { panic!() };
    let (shift, angle) = apart(got, &undo(&there), apply(&there, [0.045, 0.02, 0.025]));
    assert!(shift < 2e-3 && angle.to_degrees() < 2.0, "{shift:e} {angle:e}");
    assert_eq!((a.status(), w.journal().len()), (AlignmentStatus::Ok, 1));
    let record = at(&made, "record");
    for k in ["seed", "voxel_size_m", "k", "method", "hints_digest"] {
        at(record, k);
    }
    assert_eq!((at(record, "seed"), at(&made, "outcome")), (&V::Num(1.0), &V::Str("unique".into())));
    let mut again = Workspace::default();
    again.replay_run(&w.journal()[0], &one).unwrap();
    assert_eq!(again.journal(), w.journal());

    let block = sources(&put(&block()), block());
    let made = w.run_solver(PREALIGN_CMD, Some(key(0x11)), &call(""), &block, ACTOR).unwrap();
    assert_eq!(w.model.get(&key(0x11)).unwrap().status(), AlignmentStatus::Ambiguous);
    let V::Arr(list) = at(&made, "candidates") else { panic!() };
    assert!(list.len() >= 4);
    assert_eq!(at(&made, "selected"), &V::Arr((0..4).map(|i| V::Num(f64::from(i))).collect()));
    let made = w.run_solver(PREALIGN_CMD, Some(key(0x12)), &call(r#","candidate_index":1"#), &block, ACTOR).unwrap();
    assert_eq!(at(&made, "outcome"), &V::Str("chosen_by_user".into()));
    assert_eq!(w.model.get(&key(0x12)).unwrap().status(), AlignmentStatus::Ok);
    assert_eq!(at(at(&made, "transform"), "t"), at(at(&list[1], "transform"), "t"));

    let few = sources(&put(&bracket())[..50], bracket());
    let mut fails = |sources: &Sources, more: &str| {
        let journal = w.journal().len();
        let e = w.run_solver(PREALIGN_CMD, Some(key(0x13)), &call(more), sources, ACTOR).unwrap_err();
        assert_eq!(w.journal().len(), journal);
        e.code
    };
    assert_eq!(fails(&few, ""), "insufficient_data");
    assert_eq!(fails(&block, r#","candidate_index":60"#), "candidate_out_of_range");
    assert_eq!(fails(&block, r#","k_candidates":65"#), "invalid_k");
    // Nothing keeps this scan upright: the hint leaves no candidate.
    assert_eq!(fails(&one, r#","up":[0,0,1],"up_tolerance":0.01"#), "no_candidate_matches_hints");
}

/// A part that fits in several ways says so in everything that is made from the search: with where else it fits, how
/// well, and who chose this one. It does so also after the search is deleted, in a frame, and when the project was
/// opened from its journal. Where nobody searched, that is what it says.
#[test]
fn an_alignment_says_where_else_the_part_fits() {
    let twin = |w: &Workspace, n: u8| w.has_doubt(key(n), "symmetric_part") && !w.fits_another_way(key(n));
    let there = pose(POSES[1].0, POSES[1].1);
    let points: Vec<P3> = scan(&block(), 6000, 9, 0.0).iter().map(|p| apply(&there, *p)).collect();
    let block = sources(&points, block());
    let mut w = Workspace::default();
    let found = w.run_solver(PREALIGN_CMD, Some(key(0x11)), &call(""), &block, ACTOR).unwrap();
    w.run_solver(PREALIGN_CMD, Some(key(0x12)), &call(r#","candidate_index":1"#), &block, ACTOR).unwrap();
    let fit = |w: &mut Workspace, n: u8, parent: &str| {
        let p = format!(r#"{{"measured":"{}","reference":"{}"{parent}}}"#, key(1), key(2));
        let made = w.run_solver(BESTFIT_CMD, Some(key(n)), &parse(p.as_bytes()).unwrap(), &block, ACTOR).unwrap();
        // The answer says it at once when nobody looked, and the event does not.
        let V::Obj(o) = &made else { panic!() };
        let hint = o.get("other_poses").map(|v| format!("{v:?}"));
        assert!(!hint.is_some_and(|h| h.contains("fid align run-prealign")));
        assert!(!String::from_utf8_lossy(w.journal().last().unwrap()).contains("not_searched"));
        assert_eq!(w.model.get(&key(n)).unwrap().status(), AlignmentStatus::Ok);
    };
    fit(&mut w, 0x13, &format!(r#","parent":"{}""#, key(0x12)));
    let frame = format!(r#"{{"name":"part","mode":"from_alignment","source":"{}"}}"#, key(0x13));
    w.execute("align.create_frame@1", Some(key(0x20)), &parse(frame.as_bytes()).unwrap()).unwrap();

    let V::Arr(list) = at(&found, "candidates") else { panic!() };
    let checked = |w: &Workspace| {
        let read = parse(format!(r#"{{"id":"{}"}}"#, key(0x13)).as_bytes()).unwrap();
        let said = at(&w.read(fid_align::GET_ALIGNMENT, &read).unwrap(), "statement").clone();
        assert_eq!((at(&said, "state"), at(at(&said, "uncertainty"), "state")), (&s("ok"), &s("not_stated")));
        let poses = at(&said, "other_poses");
        assert_eq!((at(poses, "state"), at(poses, "outcome")), (&s("searched"), &s("chosen_by_user")));
        assert_eq!(at(at(poses, "chosen_by"), "principal"), &s(ACTOR.principal));
        assert_eq!(at(at(poses, "taken"), "rank"), &V::Num(1.0));
        let V::Arr(others) = at(poses, "others") else { panic!() };
        let alike: Vec<_> = others.iter().filter(|o| at(o, "fits_as_well") == &V::Bool(true)).collect();
        // Half a turn about each of three axes: the three others, each with its place and its residual.
        assert_eq!(alike.iter().map(|o| at(o, "rank").clone()).collect::<Vec<_>>(), [0., 2., 3.].map(V::Num));
        for (o, c) in alike.iter().zip([0, 2, 3]) {
            assert_eq!(at(o, "root_transform"), at(&list[c], "transform"));
            assert_eq!(at(o, "trimmed_rms_m"), at(&list[c], "trimmed_rms_m"));
        }
        let V::Arr(warnings) = at(&said, "warnings") else { panic!() };
        assert!(warnings.is_empty(), "{warnings:?}");
        // The whole block looks the same in them, so that is a note.
        let V::Arr(notes) = at(&said, "notes") else { panic!() };
        assert_eq!(at(&notes[0], "code"), &s("symmetric_part"));
        assert!(notes.iter().all(|w| matches!(at(w, "text"), V::Str(t) if t.len() > 40)), "{notes:?}");
        assert!(w.stamp(key(0x13)).unwrap().notes().contains(&"symmetric_part"));
        assert!(twin(w, 0x20));
    };
    checked(&w);
    let mut opened = Workspace::default();
    for e in w.journal() {
        match opened.restore_run(e) {
            Ok(()) => (),
            Err(_) => drop(opened.replay(e).unwrap()),
        }
    }
    checked(&opened);
    let gone = format!(r#"{{"alignment":"{}","mode":"re_parent"}}"#, key(0x12));
    w.execute_by("align.delete_alignment@1", None, &parse(gone.as_bytes()).unwrap(), Some(&ACTOR), &Default::default())
        .unwrap();
    assert!(twin(&w, 0x13) && twin(&w, 0x20));

    // Started from numbers that somebody gave, near the place.
    let back = undo(&there);
    let row = |i: usize| back.r()[i].iter().chain([&back.t()[i]]).map(|x| x.to_string()).collect::<Vec<_>>().join(",");
    let given = format!(
        r#"{{"form":"matrix4","order":"row_major","length_unit":"m","direction":"data_to_reference",
            "matrix":[{},{},{},0,0,0,1]}}"#,
        row(0),
        row(1),
        row(2)
    );
    let given = parse(given.as_bytes()).unwrap();
    w.run_solver(fid_align::SET_MATRIX, Some(key(0x14)), &given, &Sources::default(), ACTOR).unwrap();
    fit(&mut w, 0x15, &format!(r#","parent":"{}""#, key(0x14)));
    assert_eq!(at(at(&w.statement(key(0x15)), "other_poses"), "state"), &s("tried"));
    // Nobody searched, and a try of half a turn shows it all the same (D-131).
    assert!(twin(&w, 0x15));
    // One of which only the search of a part with one place is behind.
    let one = sources(&scan(&bracket(), 6000, 9, 0.0), bracket());
    w.run_solver(PREALIGN_CMD, Some(key(0x16)), &call(""), &one, ACTOR).unwrap();
    let said = w.statement(key(0x16));
    assert_eq!(at(at(&said, "other_poses"), "outcome"), &s("unique"));
    assert!(!w.fits_another_way(key(0x16)));
    assert_eq!(at(at(&w.statement(key(0x77)), "other_poses"), "state"), &s("not_stated"));
}

/// The mark goes with everything whose place comes from the search, and with nothing else.
#[test]
fn the_mark_follows_the_place() {
    let there = pose(POSES[1].0, POSES[1].1);
    let points: Vec<P3> = scan(&block(), 6000, 9, 0.0).iter().map(|p| apply(&there, *p)).collect();
    let block = sources(&points, block());
    let mut w = Workspace::default();
    let json = |s: &str| parse(s.as_bytes()).unwrap();
    let edit = |w: &mut Workspace, c: &str, n: Option<u8>, p: String| {
        w.execute_by(c, n.map(key), &json(&p), Some(&ACTOR), &Default::default()).unwrap()
    };
    let matrix = r#"{"form":"matrix4","order":"row_major","length_unit":"m","direction":"data_to_reference",
        "matrix":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]}"#;
    w.run_solver(PREALIGN_CMD, Some(key(0x12)), &call(r#","candidate_index":1"#), &block, ACTOR).unwrap();
    // A run that finds its whole place itself, and one that keeps a turn of the search.
    let pair = |a: [i32; 3]| format!(r#"{{"measured":{a:?},"reference":{a:?}}}"#);
    let pairs = [[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]].map(pair).join(",");
    for (n, lock) in [(0x13, ""), (0x14, r#","dof_locks":["rz"]"#)] {
        let p = json(&format!(r#"{{"pairs":[{pairs}],"parent":"{}"{lock}}}"#, key(0x12)));
        w.run_solver(fid_align::RUN_POINT_PAIRS, Some(key(n)), &p, &block, ACTOR).unwrap();
    }
    assert_eq!((w.has_doubt(key(0x13), "symmetric_part"), w.has_doubt(key(0x14), "symmetric_part")), (false, true));
    // One that is moved below the search later.
    w.run_solver(fid_align::SET_MATRIX, Some(key(0x15)), &json(matrix), &block, ACTOR).unwrap();
    assert!(!w.has_doubt(key(0x15), "symmetric_part"));
    let below = format!(r#"{{"alignment":"{}","parent":"{}"}}"#, key(0x15), key(0x12));
    edit(&mut w, fid_align::SET_PARENT, None, below);
    assert!(w.has_doubt(key(0x15), "symmetric_part"));
    assert_eq!(at(at(&w.statement(key(0x15)), "other_poses"), "state"), &s("searched"));
    // A frame that hangs on it, and one in that frame.
    let nested = |more: String| format!(r#"{{"mode":"nested",{more}}}"#);
    edit(
        &mut w,
        "align.create_frame@1",
        Some(0x20),
        nested(format!(r#""name":"a","parent_alignment":"{}""#, key(0x12))),
    );
    edit(&mut w, "align.create_frame@1", Some(0x21), nested(format!(r#""name":"b","parent_frame":"{}""#, key(0x20))));
    edit(&mut w, "align.create_frame@1", Some(0x22), nested(r#""name":"c""#.into()));
    let marked = |w: &Workspace| [0x20, 0x21, 0x22].map(|n| w.has_doubt(key(n), "symmetric_part"));
    assert_eq!(marked(&w), [true, true, false]);
    let gone = format!(r#"{{"alignment":"{}","mode":"re_parent"}}"#, key(0x12));
    edit(&mut w, "align.delete_alignment@1", None, gone);
    assert_eq!(marked(&w), [true, true, false]);
    assert!(w.has_doubt(key(0x14), "symmetric_part") && !w.has_doubt(key(0x13), "symmetric_part"));

    // Nobody chose where there was one pose only, and what an older scan gave is not said of a newer one.
    let mut w = Workspace::default();
    let one = sources(&scan(&bracket(), 6000, 9, 0.0), bracket());
    w.run_solver(PREALIGN_CMD, Some(key(0x16)), &call(""), &one, ACTOR).unwrap();
    assert_eq!(at(at(&w.statement(key(0x16)), "other_poses"), "chosen_by"), &V::Null);
    let moved: Vec<P3> = scan(&bracket(), 6000, 9, 0.0).iter().map(|p| [p[0] + 0.01, p[1], p[2]]).collect();
    w.recompute(&[key(1)], Arc::new(sources(&moved, bracket()))).unwrap();
    assert_eq!(at(at(&w.statement(key(0x16)), "other_poses"), "state"), &s("not_stated"));
}

/// The scan of another part has a best pose too, and the result says that it is a poor one. A run that is
/// cancelled ends as that and stores nothing.
#[test]
fn a_foreign_scan_shows_and_a_cancelled_run_ends() {
    let mut s = sources(&scan(&block(), 6000, 9, 0.0), bracket());
    let mut w = Workspace::default();
    let made = w.run_solver(PREALIGN_CMD, Some(key(3)), &call(r#","k_candidates":1"#), &s, ACTOR).unwrap();
    assert!(format!("{:?}", at(&made, "warnings")).contains("poor_fit"), "{made:?}");
    let good = sources(&scan(&bracket(), 6000, 9, 0.0), bracket());
    let made = w.run_solver(PREALIGN_CMD, Some(key(4)), &call(""), &good, ACTOR).unwrap();
    assert!(!format!("{:?}", at(&made, "warnings")).contains("poor_fit"), "{made:?}");
    // It is found on samples of a voxel each: a start for a fit, not a place to judge the part in.
    assert!(w.is_coarse(key(4)) && w.stamp(key(4)).unwrap().coarse);
    assert!(format!("{:?}", w.stamp(key(3)).unwrap().warnings()).contains("poor_fit"));
    s.cancel = Some(Arc::new(std::sync::atomic::AtomicBool::new(true)));
    let events = w.journal().len();
    assert_eq!(w.run_solver(PREALIGN_CMD, Some(key(5)), &call(""), &s, ACTOR).unwrap_err().code, "cancelled");
    assert_eq!(w.journal().len(), events);
}

/// Cancelled while it works: the run ends well before it would have, with nothing stored. The surface
/// best-fit polls the same flag.
#[test]
fn a_run_is_cancelled_in_the_middle() {
    use fid_align::runs::BESTFIT_CMD;
    use std::{
        sync::atomic::{AtomicBool, Ordering},
        time::{Duration, Instant},
    };
    let there = pose(POSES[1].0, POSES[1].1);
    let points: Vec<P3> = scan(&bracket(), 60_000, 9, 2e-5).iter().map(|p| apply(&there, *p)).collect();
    let mut s = sources(&points, bracket());
    // Tolerances of 0 keep the best-fit busy up to its iteration limit.
    let busy = r#"{"measured":"A","reference":"B","metric":"point_to_point","translation_tol":0,"rotation_tol":0,"objective_rel_tol":0,"max_iterations":100000}"#;
    let busy = busy.replace("\"A\"", &format!("\"{}\"", key(1))).replace("\"B\"", &format!("\"{}\"", key(2)));
    for (command, p) in [(PREALIGN_CMD, call("")), (BESTFIT_CMD, parse(busy.as_bytes()).unwrap())] {
        let flag = Arc::new(AtomicBool::new(false));
        s.cancel = Some(Arc::clone(&flag));
        let mut w = Workspace::default();
        let (started, late) = (Instant::now(), Duration::from_millis(150));
        let end = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(late);
                flag.store(true, Ordering::Release);
            });
            w.run_solver(command, Some(key(3)), &p, &s, ACTOR).map(|_| ()).map_err(|e| e.code)
        });
        assert_eq!(end, Err("cancelled".to_string()), "{command}");
        assert!(started.elapsed() >= late, "{command} was working when it was cancelled");
        assert_eq!((w.journal().len(), w.model.len()), (0, 0));
    }
}
