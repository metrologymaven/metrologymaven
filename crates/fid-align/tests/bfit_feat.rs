//! ALN.BFIT.FEAT.SOLVE AC-1 to AC-5 on `fixtures/aln/bfit/feat`, and ALN.BFIT.FEAT.CMD on a workspace. The
//! planted poses come from `make_features.py`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_align::{
    rps_run::{Actor, Feature, Sources},
    runs::FEATURES_CMD,
    workspace::Workspace,
    AlignmentStatus, PrincipalKind,
};
use fid_align_solve::{
    bestfit_features,
    feat_dev::{FeaturePair, FittedFeature, NominalFeature},
    Dof, DofLocks, FeatError, FeatMode, FeatOutput, FeatParams, FitStatus, FrameContext, FreeDirection, LockFrameRef,
    StopCriteria, Threshold, WeightedPair,
};
use fid_canon::{parse, CValue as V};
use fid_geo_frame::{Frame, FrameId, FrameKind, FrameTree, Rigid, Transform};
use fid_uuid::Uuid;
use std::sync::Arc;

type P3 = [f64; 3];

fn at<'a>(v: &'a V, k: &str) -> &'a V {
    if let V::Obj(o) = v {
        o.get(k).unwrap_or_else(|| panic!("no {k}"))
    } else {
        panic!("{v:?}")
    }
}
fn num(v: &V) -> f64 {
    if let V::Num(x) = v {
        *x
    } else {
        panic!("{v:?}")
    }
}
fn vec3(v: &V) -> P3 {
    let V::Arr(a) = v else { panic!("{v:?}") };
    [num(&a[0]), num(&a[1]), num(&a[2])]
}
fn fixture(name: &str) -> V {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/aln/bfit/feat/");
    parse(&std::fs::read(format!("{dir}{name}")).unwrap()).unwrap()
}
fn planted(doc: &V) -> Rigid {
    let V::Arr(r) = at(at(doc, "pose"), "r") else { panic!() };
    Rigid::new([vec3(&r[0]), vec3(&r[1]), vec3(&r[2])], vec3(at(at(doc, "pose"), "t"))).unwrap()
}
fn pairs(list: &V) -> Vec<WeightedPair> {
    let V::Arr(list) = list else { panic!() };
    list.iter()
        .enumerate()
        .map(|(index, p)| {
            let (m, n) = (at(p, "measured"), at(p, "nominal"));
            let V::Str(kind) = at(p, "type") else { panic!() };
            let (measured, nominal) = match kind.as_str() {
                "plane" => (
                    FittedFeature::Plane {
                        centroid: vec3(at(m, "centroid")),
                        normal: vec3(at(m, "normal")),
                        support_radius: 0.05,
                    },
                    NominalFeature::Plane { point: vec3(at(n, "point")), normal: vec3(at(n, "normal")) },
                ),
                "circle" => (
                    FittedFeature::Circle {
                        centre: vec3(at(m, "centre")),
                        normal: vec3(at(m, "normal")),
                        diameter: num(at(m, "diameter")),
                    },
                    NominalFeature::Circle {
                        centre: vec3(at(n, "centre")),
                        normal: vec3(at(n, "normal")),
                        diameter: num(at(n, "diameter")),
                    },
                ),
                "cylinder" => (
                    FittedFeature::Cylinder {
                        point: vec3(at(m, "point")),
                        axis: vec3(at(m, "axis")),
                        diameter: num(at(m, "diameter")),
                    },
                    NominalFeature::Cylinder {
                        point: vec3(at(n, "point")),
                        axis: vec3(at(n, "axis")),
                        diameter: num(at(n, "diameter")),
                        length: num(at(n, "length")),
                    },
                ),
                other => panic!("{other}"),
            };
            let pair = FeaturePair { index, measured, nominal };
            WeightedPair { pair, weight: 1.0, use_size: false, length_scale: None }
        })
        .collect()
}
fn points(list: &[(P3, P3)]) -> Vec<WeightedPair> {
    list.iter()
        .enumerate()
        .map(|(index, (m, n))| WeightedPair {
            pair: FeaturePair {
                index,
                measured: FittedFeature::Point { position: *m },
                nominal: NominalFeature::Point { position: *n },
            },
            weight: 1.0,
            use_size: false,
            length_scale: None,
        })
        .collect()
}
fn solve(
    pairs: &[WeightedPair],
    edit: impl FnOnce(&mut FeatParams<'_>),
    start: &Rigid,
) -> Result<FeatOutput, FeatError> {
    let tree = FrameTree::new();
    let mut params = FeatParams {
        mode: FeatMode::ThreeD,
        locks: DofLocks::NONE,
        lock_frame: LockFrameRef::Parent,
        frames: FrameContext { tree: &tree, parent: tree.world() },
        stop: StopCriteria::default(),
        cond_threshold: Threshold::default(),
    };
    edit(&mut params);
    bestfit_features(pairs, &params, start)
}
/// The translation and the rotation between two poses, by hand.
fn apart(a: &Rigid, b: &Rigid) -> (f64, f64) {
    let dt = (0..3).map(|k| (a.t()[k] - b.t()[k]).powi(2)).sum::<f64>().sqrt();
    let dr = (0..9).map(|k| (a.r()[k / 3][k % 3] - b.r()[k / 3][k % 3]).powi(2)).sum::<f64>();
    (dt, (dr / 2.0).sqrt())
}
fn about(axis: usize, angle: f64, t: P3) -> Rigid {
    let (s, c) = angle.sin_cos();
    let (i, j) = ((axis + 1) % 3, (axis + 2) % 3);
    let mut r = [[0.0; 3]; 3];
    r[axis][axis] = 1.0;
    (r[i][i], r[j][j], r[i][j], r[j][i]) = (c, c, -s, s);
    Rigid::new(r, t).unwrap()
}

#[test]
fn ac1_the_block_comes_back_to_the_planted_pose() {
    let doc = fixture("block_holes.json");
    let truth = planted(&doc);
    let set = pairs(at(&doc, "pairs"));
    let out = solve(&set, |_| (), &Rigid::IDENTITY).unwrap();
    assert_eq!(out.status, FitStatus::Ok);
    let (dt, dr) = apart(&out.pose.pose(), &truth);
    assert!(dt < 1e-9 && dr < 1e-9, "{dt:e} {dr:e}");
    // A plane gives 3 components, a circle 5, a cylinder 4: one entry each.
    assert_eq!((out.report.len(), out.labels.len()), (3 + 4 * 5 + 4, 27));
    assert_eq!(out.history.len() as u64, out.iterations);
    assert_eq!(out.diagnostics.n_unobservable(), 0);
    assert_eq!(out.length_scales, [0.05, 0.008, 0.008, 0.008, 0.01, 0.06]);
    // The lock frame does not matter without locks, and a start elsewhere leads to the same pose.
    let mut tree = FrameTree::new();
    let id = FrameId::from_bytes([7; 16]);
    let to_parent = Transform::Rigid(about(0, 0.4, [0.3, -0.2, 0.1]));
    let parent = Some(tree.world());
    tree.insert(Frame { id, name: "fixture".into(), kind: FrameKind::User, parent, to_parent }).unwrap();
    let frames = FrameContext { tree: &tree, parent: tree.world() };
    let start = about(2, 0.1, [0.01, 0.0, 0.0]);
    let params = FeatParams {
        mode: FeatMode::ThreeD,
        locks: DofLocks::NONE,
        lock_frame: LockFrameRef::Id(id),
        frames,
        stop: StopCriteria::default(),
        cond_threshold: Threshold::default(),
    };
    let (dt, dr) = apart(&bestfit_features(&set, &params, &start).unwrap().pose.pose(), &truth);
    assert!(dt < 1e-9 && dr < 1e-9, "{dt:e} {dr:e}");
}

#[test]
fn ac2_a_plate_moves_only_in_its_plane() {
    let doc = fixture("plate_2d.json");
    let truth = planted(&doc);
    let set = pairs(at(&doc, "pairs"));
    // Out of the plane the start stays as it is.
    let start = Rigid::new(Rigid::IDENTITY.r(), [0.0, 0.0, 0.25]).unwrap();
    let out = solve(&set, |p| p.mode = FeatMode::TwoD(FrameId::WORLD), &start).unwrap();
    let pose = out.pose.pose();
    assert_eq!(out.status, FitStatus::Ok);
    assert!((pose.t()[2] - 0.25).abs() < 1e-12);
    assert!([pose.r()[2][0], pose.r()[2][1], pose.r()[0][2], pose.r()[1][2]].iter().all(|x| x.abs() < 1e-12));
    let flat = Rigid::new(pose.r(), [pose.t()[0], pose.t()[1], 0.0]).unwrap();
    let (dt, dr) = apart(&flat, &truth);
    assert!(dt < 1e-9 && dr < 1e-9, "{dt:e} {dr:e}");
    assert_eq!(out.plane.unwrap().0, FrameId::WORLD);
    assert_eq!(out.report.len(), 6);
    let with_frame = solve(
        &set,
        |p| (p.mode, p.lock_frame) = (FeatMode::TwoD(FrameId::WORLD), LockFrameRef::Id(FrameId::WORLD)),
        &start,
    );
    assert_eq!(with_frame.unwrap_err().code(), "lock_frame_in_2d");
}

#[test]
fn ac3_open_directions_are_named() {
    // Two points on the x axis leave the turn about it.
    let two = points(&[([0.1, 0., 0.], [0.1, 0., 0.]), ([0.3, 0., 0.], [0.3, 0., 0.])]);
    let e = solve(&two, |_| (), &Rigid::IDENTITY).unwrap_err();
    assert_eq!(e, FeatError::Underdetermined { directions: vec![FreeDirection::Parameter(Dof::Rx)] });
    assert_eq!((e.code(), e.to_string().ends_with("nothing determines rx")), ("underdetermined_feature_set", true));
    // On a line beside the origin it is a turn with a shift: one generic twist.
    let two = points(&[([0.1, 0.2, 0.], [0.1, 0.2, 0.]), ([0.3, 0.2, 0.], [0.3, 0.2, 0.])]);
    let FeatError::Underdetermined { directions } = solve(&two, |_| (), &Rigid::IDENTITY).unwrap_err() else {
        panic!()
    };
    let [FreeDirection::Twist(v)] = directions[..] else { panic!("{directions:?}") };
    // It leaves (x, 0.2, 0) where it is: v + w x p = 0 with w along x.
    let k = v[3];
    assert!(k.abs() > 0.9 && (v[2] + k * 0.2).abs() < 1e-12, "{v:?}");
    assert!([v[0], v[1], v[4], v[5]].iter().all(|x| x.abs() < 1e-12), "{v:?}");
    // With that direction locked the rest is determined.
    assert!(solve(&two, |p| p.locks = DofLocks::NONE.with(Dof::Rx), &Rigid::IDENTITY).is_ok());
    let one = solve(&two[..1], |_| (), &Rigid::IDENTITY).unwrap_err();
    assert!(matches!(one, FeatError::Underdetermined { directions } if directions.len() == 3));
}

#[test]
fn ac4_a_limit_gives_the_best_pose_seen() {
    let doc = fixture("block_holes.json");
    let set = pairs(at(&doc, "pairs"));
    let start = about(1, 20f64.to_radians(), [0.0; 3]);
    let one = |p: &mut FeatParams<'_>| p.stop.max_iterations = 1;
    let out = solve(&set, one, &start).unwrap();
    assert_eq!((out.status, out.verdict.as_str()), (FitStatus::NotConverged, "stopped(max_iterations)"));
    let whole = solve(&set, |_| (), &start).unwrap();
    assert_eq!(whole.status, FitStatus::Ok);
    // The objective of the pose is the sum of the squares of its report.
    let sum = |o: &FeatOutput| o.report.entries(0, 99).map(|e| e.residual.value().powi(2)).sum::<f64>();
    let after = out.history.objectives()[0];
    let at_start = {
        let far = solve(&set, |p| (p.stop.max_iterations, p.locks) = (1, DofLocks::from_bits(0x1f).unwrap()), &start);
        sum(&far.unwrap())
    };
    assert!(sum(&out) <= after * (1.0 + 1e-12) && sum(&out) < at_start, "{} {after} {at_start}", sum(&out));
}

#[test]
fn ac5_noise_gives_these_bits() {
    let doc = fixture("block_holes.json");
    let set = pairs(at(&doc, "noisy"));
    let out = solve(&set, |_| (), &Rigid::IDENTITY).unwrap();
    assert_eq!(out, solve(&set, |_| (), &Rigid::IDENTITY).unwrap());
    let (dt, dr) = apart(&out.pose.pose(), &planted(&doc));
    assert!(dt < 2e-5 && dr < 5e-4 && dt > 1e-9, "{dt:e} {dr:e}");
    // Pinned from x86-64 Linux, so that a run on any other platform is compared with it.
    let bits = fid_canon::digest_bytes(
        &out.pose
            .pose()
            .r()
            .iter()
            .flatten()
            .chain(&out.pose.pose().t())
            .flat_map(|x| x.to_le_bytes())
            .collect::<Vec<_>>(),
    );
    assert_eq!(bits.to_string(), "sha256:6ba684fee99b84dd1066707f17bdc4171adc371253ba78a88d8f60e1b121d652");
}

#[test]
fn weights_types_and_sizes() {
    let doc = fixture("block_holes.json");
    let set = pairs(at(&doc, "noisy"));
    let weighted = |w: f64| {
        let mut set = set.clone();
        set[4].weight = w;
        solve(&set, |_| (), &Rigid::IDENTITY)
    };
    for bad in [-1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(weighted(bad).unwrap_err().code(), "invalid_weight");
    }
    // Weight 0 is as if the pair were not there, but the report still shows it.
    let zero = weighted(0.0).unwrap();
    let without: Vec<_> = set.iter().enumerate().filter(|(i, _)| *i != 4).map(|(_, p)| *p).collect();
    let (dt, dr) = apart(&zero.pose.pose(), &solve(&without, |_| (), &Rigid::IDENTITY).unwrap().pose.pose());
    assert!(dt < 1e-15 && dr < 1e-15);
    assert_eq!((zero.report.len(), zero.report.stats().n_rejected()), (27, 5));
    // A heavy pair is met better.
    let miss = |o: &FeatOutput| o.report.entries(18, 5).map(|e| e.residual.value().abs()).fold(0.0, f64::max);
    assert!(miss(&weighted(1e4).unwrap()) < miss(&weighted(1.0).unwrap()) / 10.0);

    let mut mixed = set.clone();
    mixed[1].pair.nominal = mixed[0].pair.nominal;
    assert_eq!(solve(&mixed, |_| (), &Rigid::IDENTITY).unwrap_err().code(), "pair_type_mismatch");
    assert_eq!(solve(&set, |p| p.locks = DofLocks::ALL, &Rigid::IDENTITY).unwrap_err().code(), "all_dof_locked");
}

// ------------------------------------------------------------------ the command

fn key(n: u8) -> Uuid {
    Uuid::parse(&format!("0190a3b2-0000-7000-8000-0000000000{n:02x}")).unwrap()
}
fn digest(n: u8) -> fid_types::Digest {
    fid_types::Digest::from_bytes([n; 32])
}
/// The block as features of a project: measured ones from 1, nominal ones from 0x21.
fn sources(doc: &V) -> Sources {
    use fid_fit::contract::FittedFeature as F;
    let mut s = Sources::default();
    let V::Arr(list) = at(doc, "pairs") else { panic!() };
    for (i, p) in list.iter().enumerate() {
        for (base, side) in [(1, "measured"), (0x21, "nominal")] {
            let v = at(p, side);
            let r = |v: &V| num(at(v, "diameter")) / 2.0;
            let feature = match at(p, "type") {
                V::Str(k) if k == "plane" => {
                    let place = if side == "measured" { "centroid" } else { "point" };
                    F::Plane { p: vec3(at(v, place)), n: vec3(at(v, "normal")) }
                }
                V::Str(k) if k == "circle" => {
                    F::Circle3 { c: vec3(at(v, "centre")), n: vec3(at(v, "normal")), r: r(v) }
                }
                _ => F::Cylinder { p: vec3(at(v, "point")), d: vec3(at(v, "axis")), r: r(v) },
            };
            let n = base + i as u8;
            s.features.insert(key(n), Feature { digest: digest(n), feature, extent: Some(0.03) });
        }
    }
    s
}
const ACTOR: Actor<'static> = Actor { principal: "user:a", kind: PrincipalKind::Human, session: None };

fn block_params(more: &str) -> V {
    let pair = |i: u8| format!(r#"{{"measured":"{}","nominal":"{}"}}"#, key(1 + i), key(0x21 + i));
    let pairs: Vec<String> = (0..6).map(pair).collect();
    parse(format!(r#"{{"pairs":[{}]{more}}}"#, pairs.join(",")).as_bytes()).unwrap()
}

/// CMD AC-1 to AC-5: one alignment, one event, the refusals, an edit of one circle and exact replay.
#[test]
fn the_command_wraps_records_and_recomputes() {
    let doc = fixture("block_holes.json");
    let sources = sources(&doc);
    let mut w = Workspace::default();
    let made = w.run_solver(FEATURES_CMD, Some(key(0x50)), &block_params(""), &sources, ACTOR).unwrap();
    let a = w.model.get(&key(0x50)).unwrap().clone();
    let Transform::Rigid(pose) = a.transform() else { panic!() };
    let (dt, dr) = apart(pose, &planted(&doc));
    assert!(dt < 1e-9 && dr < 1e-9, "{dt:e} {dr:e}");
    assert_eq!((a.inputs().len(), w.journal().len()), (12, 1));
    let record = at(&made, "record");
    for k in ["mode", "locks", "weights_digest", "stop_criteria", "stop_reason", "pairs", "locks_digest"] {
        at(record, k);
    }
    assert_eq!(num(at(&at_index(at(record, "pairs"), 0), "length_scale_m")), 0.03);
    assert_eq!(at(&made, "algorithm"), &V::Str("align.bestfit.features@1.1.0".into()));

    let fails = |w: &Workspace, sources: &Sources, params: &V, code: &str| {
        let mut w = w.clone();
        let e = w.run_solver(FEATURES_CMD, Some(key(0x51)), params, sources, ACTOR).unwrap_err();
        assert_eq!((e.code.as_str(), w.journal().len()), (code, 1), "{e:?}");
        e
    };
    let mut gone = sources.clone();
    gone.features.remove(&key(3));
    let e = fails(&w, &gone, &block_params(""), "element_not_found");
    assert_eq!(e.detail, V::Str(key(3).to_string()));
    fails(&w, &sources, &block_params(r#","mode":"2d""#), "working_plane_required");
    fails(&w, &sources, &block_params(r#","mode":"2d","working_plane":"nowhere""#), "frame_not_found");
    let short = w.clone().run_solver(FEATURES_CMD, None, &block_params(r#","max_iterations":1"#), &sources, ACTOR);
    let short = short.unwrap();
    assert_eq!(at(&short, "status"), &V::Str("not_converged".into()));
    let V::Str(advice) = at(&short, "advice") else { panic!("{short:?}") };
    assert!(at(&short, "estimated_rest") == &V::Null && advice.contains("raise max_iterations"), "{advice}");
    let rest = at(&made, "estimated_rest");
    assert!(num(at(rest, "translation")) <= 1e-9 && num(at(rest, "rotation")) <= 1e-9, "{rest:?}");

    let mut again = Workspace::default();
    again.replay_run(&w.journal()[0], &sources).unwrap();
    assert_eq!((again.journal(), again.model.get(&key(0x50))), (w.journal(), Some(&a)));

    // One measured circle moves by 0.1 mm: the alignment is outdated, then solved again in place.
    let mut edited = sources.clone();
    let f = edited.features.get_mut(&key(2)).unwrap();
    f.digest = digest(0x99);
    if let fid_fit::contract::FittedFeature::Circle3 { c, .. } = &mut f.feature {
        c[0] += 1e-4;
    }
    w.mark_outdated(|id| edited.features.get(id).map(|f| f.digest)).unwrap();
    assert_eq!(w.model.get(&key(0x50)).unwrap().status(), AlignmentStatus::Outdated);
    w.recompute(&[key(2)], Arc::new(edited.clone())).unwrap();
    let now = w.model.get(&key(0x50)).unwrap();
    let fresh = Workspace::default().run_solver(FEATURES_CMD, None, &block_params(""), &edited, ACTOR).unwrap();
    assert_eq!((now.status(), now.id()), (AlignmentStatus::Ok, key(0x50)));
    assert_ne!(now.transform(), a.transform());
    assert_eq!(at(&fresh, "report_digest"), &V::Str(now.report().digest.to_string()));
}
fn at_index(v: &V, i: usize) -> V {
    if let V::Arr(a) = v {
        a[i].clone()
    } else {
        panic!()
    }
}

/// A cone that opens the other way fits in every number, because the deviation flips its axis. It is
/// refused all the same. A plane may have either sign.
#[test]
fn a_reversed_cone_is_another_feature() {
    let cone = |axis: P3| FittedFeature::Cone { apex: [0.01, 0.02, 0.03], axis, half_angle: 0.3 };
    let nominal = NominalFeature::Cone { apex: [0.01, 0.02, 0.03], axis: [0., 0., 1.], half_angle: 0.3, length: 0.02 };
    let run = |sign: f64, weight: f64| {
        let mut all = points(&[([0.1, 0.02, 0.03], [0.1, 0.02, 0.03]), ([0.01, 0.1, 0.03], [0.01, 0.1, 0.03])]);
        let pair = FeaturePair { index: 2, measured: cone([0., 0., sign]), nominal };
        all.push(WeightedPair { pair, weight: 1.0, use_size: false, length_scale: None });
        all.extend(points(&[([0.05, 0.05, 0.05], [0.05, 0.05, 0.05])]));
        all[3].weight = weight;
        let tree = FrameTree::new();
        let params = FeatParams {
            mode: FeatMode::ThreeD,
            locks: DofLocks::NONE,
            lock_frame: LockFrameRef::Parent,
            frames: FrameContext { tree: &tree, parent: FrameId::WORLD },
            stop: StopCriteria::default(),
            cond_threshold: Threshold::default(),
        };
        bestfit_features(&all, &params, &Rigid::IDENTITY)
    };
    assert_eq!(run(-1.0, 1.0).unwrap_err().code(), "reversed_feature");
    // One pair without weight takes nothing from the weights of the others.
    let report = run(1.0, 0.0).unwrap().report;
    assert!(report.stats().weighted_rms().is_some());
    assert_eq!(report.stats().n_rejected(), 3);
}

/// Three points half a turn away: Gauss-Newton has no slope there, and says so instead of a fit.
#[test]
fn half_a_turn_away_is_no_fit() {
    let all = points(&[
        ([0.05, 0., 0.], [-0.05, 0., 0.]),
        ([-0.05, 0., 0.], [0.05, 0., 0.]),
        ([0., 0.03, 0.], [0., -0.03, 0.]),
        ([0., -0.03, 0.], [0., 0.03, 0.]),
        ([0., 0., 0.04], [0., 0., 0.04]),
    ]);
    let tree = FrameTree::new();
    let params = FeatParams {
        mode: FeatMode::ThreeD,
        locks: DofLocks::NONE,
        lock_frame: LockFrameRef::Parent,
        frames: FrameContext { tree: &tree, parent: FrameId::WORLD },
        stop: StopCriteria::default(),
        cond_threshold: Threshold::default(),
    };
    let e = bestfit_features(&all, &params, &Rigid::IDENTITY).unwrap_err();
    assert_eq!(e.code(), "not_a_minimum", "{e}");
}

/// A single point, and features in a row, have an extent of 0 in some directions. They are held all the same.
#[test]
fn few_features_can_hold_a_part() {
    let shift = about(0, 0.0, [1e-3, -2e-3, 5e-4]);
    let back = |pose: &Rigid, p: P3| Transform::Rigid(*pose).inverse().unwrap().apply_point(&p).unwrap();
    let one = points(&[(back(&shift, [0.1, 0.05, 0.02]), [0.1, 0.05, 0.02])]);
    let turns = DofLocks::NONE.with(Dof::Rx).with(Dof::Ry).with(Dof::Rz);
    let out = solve(&one, |p| p.locks = turns, &Rigid::IDENTITY).unwrap();
    assert_eq!((out.status, out.advice), (FitStatus::Ok, None));

    // The normals of the two planes hold the turn about the row.
    let pose = about(0, 0.01, [3e-4, 2e-4, 5e-4]);
    let at = [[0.0; 3], [0.05, 0.0, 0.0], [0.1, 0.0, 0.0], [0.2, 0.0, 0.0]];
    let mut row = points(&at.map(|p| (back(&pose, p), p)));
    for (pair, normal) in row.iter_mut().zip([[0.0, 0.0, 1.0], [0.0, 1.0, 0.0]]) {
        let (NominalFeature::Point { position }, zero) = (pair.pair.nominal, back(&pose, [0.0; 3])) else { panic!() };
        let tip = back(&pose, normal);
        let measured = std::array::from_fn(|i| tip[i] - zero[i]);
        pair.pair.measured =
            FittedFeature::Plane { centroid: back(&pose, position), normal: measured, support_radius: 0.05 };
        pair.pair.nominal = NominalFeature::Plane { point: position, normal };
    }
    let out = solve(&row, |_| (), &Rigid::IDENTITY).unwrap();
    assert_eq!((out.status, out.advice), (FitStatus::Ok, None));
    let (shift, turn) = apart(&out.pose.pose(), &pose);
    assert!(shift < 1e-14 && turn < 1e-14, "{shift:e} {turn:e}");
}
